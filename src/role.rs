//! 명령줄과 작업 폴더로 「무슨 작업인가」를 알아낸다.
//!
//! 명령줄에는 비밀 값이 섞일 수 있다. 여기서 작업 이름만 뽑고 원문은 어디에도 남기지 않는다.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum Role {
    /// 스스로 묶음이 되는 개발 작업.
    Task(String),
    /// 코딩 에이전트 세션. 딸린 보조 프로그램을 함께 묶는다.
    Agent,
    /// 에이전트가 명령을 실행할 때 거치는 셸. 이 아래의 작업은 세션에 묶지 않는다.
    Shell,
    /// 스스로는 의미가 없어 부모를 따라간다.
    None,
}

#[derive(Clone, Debug)]
pub struct Place {
    /// 화면에 보일 이름. worktree면 「저장소/worktree」다.
    pub label: String,
    pub root: PathBuf,
}

pub fn role(name: &str, exe: Option<&Path>, args: &[String]) -> Role {
    let lower = name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    let task = |s: &str| Role::Task(s.to_owned());
    match stem {
        "claude" => {
            let desktop = exe.is_none_or(|p| p.to_string_lossy().contains("WindowsApps"));
            if desktop { Role::None } else { Role::Agent }
        }
        "bash" | "sh" | "zsh" | "powershell" | "pwsh" => Role::Shell,
        "node" | "bun" | "deno" => node(args),
        "python" | "python3" | "py" | "uv" => python(args),
        "cargo" => match word(args.get(1)) {
            Some(w) => Role::Task(format!("cargo {w}")),
            None => task("cargo"),
        },
        "tsgo" => task("타입 검사"),
        "turbo" => task("Turbo"),
        "ffmpeg" => task("ffmpeg"),
        "dotnet" => match word(args.get(1)) {
            Some(w) => Role::Task(format!("dotnet {w}")),
            None => task("dotnet"),
        },
        _ => Role::None,
    }
}

fn node(args: &[String]) -> Role {
    // 값을 따로 받는 옵션은 다음 인자까지 건너뛴다.
    const WITH_VALUE: [&str; 9] = [
        "-r",
        "--require",
        "--import",
        "--loader",
        "--experimental-loader",
        "-C",
        "--conditions",
        "--env-file",
        "--title",
    ];
    let mut rest = args.iter().skip(1);
    let script = loop {
        let Some(a) = rest.next() else {
            return Role::Task("Node".into());
        };
        if WITH_VALUE.contains(&a.as_str()) {
            rest.next();
        } else if a == "-e" || a == "--eval" || a == "-p" {
            return Role::Task("Node 한 줄 실행".into());
        } else if !a.starts_with('-') {
            break a.replace('\\', "/");
        }
    };
    let file = script.rsplit('/').next().unwrap_or(&script);
    let stem = file.split('.').next().unwrap_or(file);
    let next = || rest.clone().find(|a| !a.starts_with('-'));

    let label = match package_of(&script) {
        Some("typescript") if stem == "tsserver" || stem == "typingsInstaller" => "타입 서버".into(),
        Some("typescript" | "vue-tsc" | "@typescript/native-preview") => "타입 검사".into(),
        Some("vite" | "@react-router/dev" | "react-router") => match word(next()) {
            Some("build") => "Vite 빌드".into(),
            _ => "Vite".into(),
        },
        Some("next") => "Next".into(),
        Some("vitest" | "jest" | "tinypool") => "테스트".into(),
        Some("eslint" | "oxlint" | "@biomejs/biome") => "린트".into(),
        Some("storybook" | "@storybook/cli") => match word(next()) {
            Some("build") => "Storybook 빌드".into(),
            _ => "Storybook".into(),
        },
        Some("playwright" | "@playwright/test" | "playwright-core") => "Playwright".into(),
        Some("tsup" | "tsdown" | "rolldown" | "rollup" | "webpack") => "번들".into(),
        Some("turbo") => "Turbo".into(),
        Some("tsx" | "ts-node" | "nodemon") => match next() {
            Some(s) => format!("Node {}", script_name(s)),
            None => "Node".into(),
        },
        // 실행을 넘겨줄 뿐이다. 이름에 스크립트를 붙여 무엇을 시작했는지 보인다.
        Some(p @ ("npm" | "pnpm" | "yarn" | "corepack")) => {
            let p = if stem.starts_with("npx") { "npx" } else { p };
            let w = rest.clone().filter(|a| !a.starts_with('-') && *a != "run" && *a != "exec");
            match word(w.into_iter().next()) {
                Some(w) => format!("{p} {w}"),
                None => p.to_owned(),
            }
        }
        Some(p) => p.to_owned(),
        None if stem == "pnpm" || stem == "yarn" => match word(next()) {
            Some(w) => format!("{stem} {w}"),
            None => stem.to_owned(),
        },
        None => format!("Node {}", script_name(&script)),
    };
    Role::Task(label)
}

fn python(args: &[String]) -> Role {
    let mut rest = args.iter().skip(1);
    while let Some(a) = rest.next() {
        if a == "-m" {
            return match word(rest.next()) {
                Some(m) => Role::Task(format!("Python {m}")),
                None => Role::Task("Python".into()),
            };
        }
        if a == "-c" {
            return Role::Task("Python 한 줄 실행".into());
        }
        if !a.starts_with('-') {
            return Role::Task(format!("Python {}", script_name(a)));
        }
    }
    Role::Task("Python".into())
}

/// `.../node_modules/vite/bin/vite.js`에서 `vite`를 꺼낸다.
fn package_of(script: &str) -> Option<&str> {
    let (_, tail) = script.rsplit_once("node_modules/")?;
    // Windows의 실행 스크립트는 `node_modules/.bin/../vite/bin/vite.js`처럼 `.bin`을 거친다.
    let tail = match tail.strip_prefix(".bin/").and_then(|t| t.trim_start_matches('/').strip_prefix("../")) {
        Some(real) => real,
        None => tail,
    };
    let mut ends = tail.match_indices('/').map(|(i, _)| i);
    let end = if tail.starts_with('@') { ends.nth(1) } else { ends.next() };
    let name = &tail[..end.unwrap_or(tail.len())];
    (name != ".bin").then_some(name)
}

/// 스크립트 이름만 남긴다. `src/main.ts`처럼 흔한 이름은 구분이 안 되지만 패키지 이름이 앞에 붙는다.
fn script_name(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ok = file.len() <= 60 && file.chars().all(|c| c.is_alphanumeric() || "._-".contains(c));
    if ok && file.contains('.') { file.to_owned() } else { "스크립트".into() }
}

/// 명령 이름처럼 보이는 짧은 낱말만 받는다. 주소나 토큰은 거른다.
fn word(arg: Option<&String>) -> Option<&str> {
    let a = arg?.as_str();
    let body = a.strip_prefix('@').unwrap_or(a);
    let ok = !body.is_empty()
        && a.len() <= 40
        && !a.contains("://")
        && body.matches(['/', '@']).count() <= 2
        && body.chars().all(|c| c.is_ascii_alphanumeric() || "-_:./@".contains(c));
    ok.then_some(a)
}

/// 작업 폴더가 속한 저장소나 worktree를 찾는다.
pub fn place(dir: &Path) -> Option<Place> {
    for root in dir.ancestors() {
        let git = root.join(".git");
        let folder = || root.file_name().map(|n| n.to_string_lossy().into_owned());
        if git.is_dir() {
            return Some(Place { label: folder()?, root: root.to_owned() });
        }
        if git.is_file() {
            let text = std::fs::read_to_string(&git).ok()?.replace('\\', "/");
            // 서브모듈이면 바깥 저장소를 찾아 계속 올라간다.
            if let Some((repo, _)) = text.split_once("/.git/worktrees/") {
                let repo = repo.rsplit('/').next().unwrap_or(repo);
                return Some(Place { label: format!("{repo}/{}", folder()?), root: root.to_owned() });
            }
        }
    }
    None
}

/// 가장 가까운 `package.json`이나 `Cargo.toml`의 이름. 저장소 루트 자체의 이름은 쓰지 않는다.
pub fn package(dir: &Path, root: &Path) -> Option<String> {
    for d in dir.ancestors().take_while(|d| *d != root && d.starts_with(root)) {
        if let Ok(text) = std::fs::read_to_string(d.join("package.json"))
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(name) = json["name"].as_str()
        {
            return Some(name.rsplit('/').next().unwrap_or(name).to_owned());
        }
        if d.join("Cargo.toml").is_file() {
            return d.file_name().map(|n| n.to_string_lossy().into_owned());
        }
    }
    None
}

/// 작업 이름 앞에 붙일 주인. 실행한 스크립트가 속한 패키지, 작업 폴더의 패키지 순으로 찾는다.
/// 둘 다 없고 스크립트 이름이 `main.py`처럼 흔하면 그 스크립트의 폴더 이름을 쓴다.
pub fn owner(cwd: &Path, args: &[String], place: Option<&Place>) -> Option<String> {
    let script = args.iter().skip(1).filter(|a| !a.starts_with('-') && !a.contains("node_modules"));
    let script = script.map(|a| cwd.join(a)).find(|p| p.is_file());
    let home = script.as_deref().and_then(Path::parent);
    if let Some(at) = place {
        let found = home.and_then(|d| package(d, &at.root)).or_else(|| package(cwd, &at.root));
        if found.is_some() {
            return found;
        }
    }
    let stem = script.as_deref()?.file_stem()?.to_string_lossy().to_ascii_lowercase();
    if !["main", "index", "server", "app", "run", "start", "dev"].contains(&stem.as_str()) {
        return None;
    }
    // `server/main.ts`의 `server`도 흔한 이름이라 한 단계 더 올라간다.
    home?
        .ancestors()
        .take_while(|d| place.is_none_or(|at| *d != at.root))
        .filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()))
        .find(|n| !["src", "server", "app", "dist", "bin", "scripts"].contains(&n.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(line: &str) -> String {
        let args: Vec<String> = line.split(' ').map(str::to_owned).collect();
        match role(&args[0], Some(Path::new("C:/x")), &args) {
            Role::Task(t) => t,
            other => format!("{other:?}"),
        }
    }

    #[test]
    fn 작업_이름을_알아낸다() {
        for (line, want) in [
            (r"node.exe X:\a\node_modules\.pnpm\vite@8\node_modules\vite\bin\vite.js --port 5173", "Vite"),
            ("node.exe a/node_modules/vite/bin/vite.js build", "Vite 빌드"),
            (r"node.exe X:\a\node_modules\.bin\\..\@react-router\dev\bin.cjs dev", "Vite"),
            (r"node.exe X:\a\node_modules\.bin\\..\typescript\bin\tsc -b", "타입 검사"),
            (r"node.exe X:\a\node_modules\.bin\\..\storybook\dist\bin\dispatcher.js build", "Storybook 빌드"),
            ("node.exe --max-old-space-size=8192 a/node_modules/typescript/lib/tsserver.js", "타입 서버"),
            ("node.exe a/node_modules/typescript/bin/tsc --noEmit", "타입 검사"),
            ("node.exe --import tsx a/node_modules/vitest/dist/workers/forks.js", "테스트"),
            ("node.exe --conditions dev src/main.ts", "Node main.ts"),
            ("node.exe a/node_modules/npm/bin/npx-cli.js -y @scope/tool@1.2", "npx @scope/tool@1.2"),
            ("node.exe a/node_modules/pnpm/bin/pnpm.cjs run dev:web", "pnpm dev:web"),
            ("cargo.exe build --release", "cargo build"),
            ("python.exe -m http.server", "Python http.server"),
        ] {
            assert_eq!(task(line), want, "{line}");
        }
    }

    #[test]
    fn 비밀로_보이는_인자는_남기지_않는다() {
        for line in [
            "node.exe a/node_modules/npm/bin/npx-cli.js https://user:secret@example.com/x",
            "node.exe -e secret()",
            "node.exe --env-file secret.env --token=secret",
            "python.exe -c secret",
            "cargo.exe secret=abc",
        ] {
            assert!(!task(line).contains("secret"), "{line} -> {}", task(line));
        }
    }
}
