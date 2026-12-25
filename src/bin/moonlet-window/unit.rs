//! 화면에서 한 덩어리로 보이는 단위. 기록의 묶음(`Key`)보다 크다.

use std::collections::HashMap;

use moonlet::bank;
use moonlet::group::{DOCKER_SELF, Key, Kind, Usage};
use moonlet::store::{Event, What};

use crate::feed::{Child, Frame, Open, Row};
use crate::icon::Icon;
use crate::settings::Lens;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Unit {
    /// worktree나 저장소. 그 안에서 도는 서버와 클로드 세션이 모두 들어간다.
    Place(String),
    /// 저장소 밖에서 도는, 이름이 있는 개발 프로그램.
    Project(String),
    /// 어디 것인지 모르는 개발 작업.
    Loose,
    /// 데스크톱 앱과 모든 세션, 세션이 켠 보조 프로그램.
    Claude,
    /// 어느 worktree의 것이든 개발 서버 모두.
    Server,
    /// 타입 검사, 린트, 테스트, 빌드.
    Check,
    /// 그 밖의 개발 작업.
    Tool,
    /// 실행 파일이 같은 것 모두.
    Program(String),
    Docker,
    Windows,
    /// Windows 가운데 원인을 알려면 따로 봐야 하는 것.
    System(String),
    /// 어느 프로세스의 것도 아닌 메모리.
    Outside,
    Bank,
    App(String),
    /// PC 전체에 대한 일.
    Pc,
    Drive(String),
}

/// Windows의 여러 부분 가운데 나눠 봐도 할 수 있는 일이 없는 것.
const CORE: [&str; 5] = ["Windows", "Windows 커널", "화면 합성(dwm)", "탐색기", "압축된 메모리"];
const CLAUDE: &str = "클로드";

impl Unit {
    /// 지난 기록과 있었던 일을 묶는 단위.
    pub fn of(key: &Key) -> Unit {
        match key.kind {
            Kind::Docker => Unit::Docker,
            Kind::Agent => Unit::Claude,
            Kind::Dev if !key.place.is_empty() => Unit::Place(key.place.clone()),
            // 작업 이름 앞에 프로젝트 이름이 붙어 있으면 그것으로 묶는다.
            Kind::Dev => match key.name.split_once(' ') {
                Some((name, task)) if task.starts_with("Python") || task.starts_with("Node") => {
                    Unit::Project(name.into())
                }
                _ => Unit::Loose,
            },
            Kind::App if key.place == bank::PLACE => Unit::Bank,
            Kind::App if key.name == "claude" => Unit::Claude,
            Kind::App => Unit::App(key.name.clone()),
            Kind::System if key.name == DOCKER_SELF => Unit::Docker,
            Kind::System if CORE.contains(&key.name.as_str()) => Unit::Windows,
            Kind::System => Unit::System(key.name.clone()),
        }
    }

    /// worktree마다 묶는다. 그 안의 클로드 세션도 함께 넣는다.
    fn place(key: &Key) -> Unit {
        match key.kind {
            Kind::Agent if !key.place.is_empty() => Unit::Place(key.place.clone()),
            _ => Unit::of(key),
        }
    }

    /// 어느 worktree의 것인지는 보지 않고 하는 일로 묶는다.
    fn work(key: &Key) -> Unit {
        match Unit::of(key) {
            Unit::Place(_) | Unit::Loose => task(&key.name),
            u => u,
        }
    }

    /// 묶음에 든 프로세스 하나를 실행 파일로 묶는다.
    fn program(key: &Key, exe: &str) -> Unit {
        match (key.kind, Unit::of(key)) {
            (Kind::Dev | Kind::Agent, _) => Unit::Program(program(exe).into()),
            // 앱이 켠 보조 프로세스는 앱에 넣는다.
            (_, Unit::App(_) | Unit::Claude) => Unit::Program(program(&key.name).into()),
            (_, u) => u,
        }
    }

    pub fn has(&self, key: &Key) -> bool {
        match self {
            Unit::Place(_) | Unit::Loose => Unit::place(key) == *self,
            Unit::Program(name) => key.kind == Kind::App && key.place.is_empty() && program(&key.name) == name,
            _ => Unit::work(key) == *self,
        }
    }

    pub fn of_event(e: &Event) -> Unit {
        match &e.item {
            Some(key) => Unit::of(key),
            None if e.what == What::Space => Unit::Drive(e.who.clone().unwrap_or_default()),
            None => Unit::Pc,
        }
    }

    pub fn name(&self) -> String {
        match self {
            Unit::Place(p) => short(p).to_owned(),
            Unit::Project(n) | Unit::System(n) | Unit::Program(n) => n.clone(),
            Unit::App(n) => friendly(n).to_owned(),
            Unit::Loose => "그 밖의 개발 작업".into(),
            Unit::Claude => CLAUDE.into(),
            Unit::Server => "개발 서버".into(),
            Unit::Check => "검사와 빌드".into(),
            Unit::Tool => "그 밖의 개발 도구".into(),
            Unit::Docker => "도커".into(),
            Unit::Windows => "Windows".into(),
            Unit::Outside => "프로그램 밖에서 쓰는 메모리".into(),
            Unit::Bank => bank::PLACE.into(),
            Unit::Pc => "PC 전체".into(),
            Unit::Drive(d) => format!("{d} 드라이브"),
        }
    }

    pub fn icon(&self) -> Icon {
        match self {
            Unit::Place(_) => Icon::Branch,
            Unit::Project(_) | Unit::Loose | Unit::Server | Unit::Tool => Icon::Prompt,
            Unit::Check => Icon::Test,
            Unit::Claude => Icon::Star,
            Unit::Program(n) => match n.as_str() {
                CLAUDE => Icon::Star,
                NODE | PYTHON | SHELL => Icon::Prompt,
                "크롬" | "엣지" | "파이어폭스" | "웨일" => Icon::Globe,
                _ => Icon::App,
            },
            Unit::Docker => Icon::Ship,
            Unit::Windows => Icon::Windows,
            Unit::System(n) if n.contains("보안") => Icon::Shield,
            Unit::System(_) => Icon::Windows,
            Unit::Bank => Icon::Bank,
            Unit::App(n) if browser(n) => Icon::Globe,
            Unit::App(_) => Icon::App,
            Unit::Outside | Unit::Pc => Icon::Pc,
            Unit::Drive(_) => Icon::Disk,
        }
    }
}

const NODE: &str = "Node.js";
const PYTHON: &str = "Python";
const SHELL: &str = "명령 창";

/// 실행 파일의 이름을 사람이 아는 이름으로 바꾼다.
fn program(exe: &str) -> &str {
    let stem = match exe.len().checked_sub(4).and_then(|i| exe.split_at_checked(i)) {
        Some((stem, end)) if end.eq_ignore_ascii_case(".exe") => stem,
        _ => exe,
    };
    match stem.to_ascii_lowercase().as_str() {
        "node" => NODE,
        "python" | "python3" | "pythonw" | "py" | "uv" => PYTHON,
        "bash" | "sh" | "cmd" | "powershell" | "pwsh" | "conhost" | "openconsole" => SHELL,
        _ => friendly(stem),
    }
}

/// 개발 작업의 이름으로 하는 일을 알아낸다.
fn task(name: &str) -> Unit {
    const CHECKS: [&str; 12] = [
        "검사",
        "타입",
        "린트",
        "테스트",
        "빌드",
        "번들",
        "turbo",
        "playwright",
        "cargo",
        "dotnet",
        "typecheck",
        "prettier",
    ];
    let name = name.to_lowercase();
    let words = || name.split(|c: char| !c.is_alphanumeric());
    let any = |all: &[&str]| words().any(|w| all.contains(&w));
    if name.contains("빌드") {
        Unit::Check
    } else if any(&["vite", "next", "storybook"]) {
        Unit::Server
    } else if any(&CHECKS) || any(&["eslint", "lint", "test", "tests", "vitest", "tsc", "build"]) {
        Unit::Check
    } else if any(&["dev", "serve", "server", "start", "preview", "main"]) {
        Unit::Server
    } else {
        Unit::Tool
    }
}

/// 묶음 하나의 그림.
pub fn icon(key: &Key) -> Icon {
    match key.kind {
        Kind::Dev => Icon::Prompt,
        Kind::Agent => Icon::Star,
        _ => Unit::of(key).icon(),
    }
}

/// 목록에 보일 묶음의 이름.
pub fn label(key: &Key) -> &str {
    if key.kind == Kind::App { friendly(&key.name) } else { &key.name }
}

/// 저장소 이름과, 도구가 겹치지 않게 뒤에 붙인 여섯 글자를 뺀다.
pub fn short(place: &str) -> &str {
    let last = place.rsplit('/').next().unwrap_or(place);
    match last.rsplit_once('-') {
        Some((name, tail)) if !name.is_empty() && tail.len() == 6 && tail.bytes().all(|b| b.is_ascii_hexdigit()) => {
            name
        }
        _ => last,
    }
}

fn browser(name: &str) -> bool {
    ["chrome", "msedge", "firefox", "whale", "brave"].contains(&name)
}

fn friendly(name: &str) -> &str {
    match name {
        "chrome" => "크롬",
        "msedge" => "엣지",
        "firefox" => "파이어폭스",
        "whale" => "웨일",
        "claude" => "클로드",
        _ => name,
    }
}

/// 단위에 든 묶음 하나. 프로그램별로 볼 때는 묶음의 일부일 수 있다.
pub struct Piece<'a> {
    pub row: &'a Row,
    pub sum: Usage,
    pub procs: Vec<&'a Child>,
    /// 묶음 전체가 들었는가.
    pub whole: bool,
}

impl<'a> Piece<'a> {
    fn all(row: &'a Row) -> Self {
        Self { row, sum: row.usage.clone(), procs: row.procs.iter().collect(), whole: true }
    }

    fn part(row: &'a Row, procs: Vec<&'a Child>) -> Self {
        let mut sum = Usage { key: row.usage.key.clone(), procs: procs.len() as u32, ..Usage::default() };
        for c in &procs {
            sum.cpu += c.cpu;
            sum.mem += c.mem;
            sum.io += c.io;
            sum.gpu = sum.gpu.max(c.gpu);
            sum.vram += c.vram;
        }
        Self { row, sum, procs, whole: false }
    }

    pub fn open(&self, unit: &Unit) -> Open {
        let key = self.row.usage.key.clone();
        if self.whole { Open::Item(key) } else { Open::Part(unit.clone(), key) }
    }

    /// 단위 안에서 보일 이름과, 뒤에 흐리게 붙일 자리.
    pub fn label(&self) -> (&str, &str) {
        let key = &self.row.usage.key;
        let name = match key.kind {
            Kind::App if key.name == "claude" => "데스크톱 앱",
            _ => label(key),
        };
        (name, if key.kind == Kind::App { "" } else { short(&key.place) })
    }
}

/// 한 단위에 든 묶음들과 합계.
pub struct Group<'a> {
    pub unit: Unit,
    pub sum: Usage,
    pub pieces: Vec<Piece<'a>>,
}

impl Group<'_> {
    pub fn total(pieces: &[Piece<'_>]) -> Usage {
        let mut out = Usage::default();
        for Piece { sum: u, .. } in pieces {
            out.cpu += u.cpu;
            out.mem += u.mem;
            out.io += u.io;
            out.net += u.net;
            out.procs += u.procs;
            // 엔진마다 따로 세지 못하므로 가장 바쁜 것의 값을 쓴다.
            out.gpu = out.gpu.max(u.gpu);
            out.vram += u.vram;
        }
        out
    }
}

fn gather<'a>(all: impl Iterator<Item = (Unit, Piece<'a>)>) -> Vec<Group<'a>> {
    let mut out: Vec<Group<'_>> = Vec::new();
    let mut at = HashMap::new();
    for (unit, piece) in all {
        let i = *at.entry(unit.clone()).or_insert_with(|| {
            out.push(Group { unit, sum: Usage::default(), pieces: Vec::new() });
            out.len() - 1
        });
        out[i].pieces.push(piece);
    }
    for g in &mut out {
        g.sum = Group::total(&g.pieces);
    }
    out
}

/// 묶음을 실행 파일마다 나눈다. 모두 같은 프로그램이면 나누지 않는다.
fn split(row: &Row) -> Vec<(Unit, Piece<'_>)> {
    let key = &row.usage.key;
    let mut by: Vec<(Unit, Vec<&Child>)> = Vec::new();
    for c in &row.procs {
        let unit = Unit::program(key, &c.name);
        match by.iter_mut().find(|(u, _)| *u == unit) {
            Some((_, all)) => all.push(c),
            None => by.push((unit, vec![c])),
        }
    }
    if by.len() < 2 {
        let unit = by.pop().map_or_else(|| Unit::program(key, &key.name), |(u, _)| u);
        return vec![(unit, Piece::all(row))];
    }
    by.into_iter().map(|(u, procs)| (u, Piece::part(row, procs))).collect()
}

/// 지금 값을 고른 방법으로 묶는다. 모두 더하면 전체 메모리와 같다.
pub fn groups(frame: &Frame, lens: Lens) -> Vec<Group<'_>> {
    let mut out = match lens {
        Lens::Program => gather(frame.rows.iter().flat_map(split)),
        Lens::Work => gather(frame.rows.iter().map(|r| (Unit::work(&r.usage.key), Piece::all(r)))),
    };
    let sum = Usage { mem: frame.outside(), ..Usage::default() };
    if sum.mem > 0 {
        out.push(Group { unit: Unit::Outside, sum, pieces: Vec::new() });
    }
    out
}

/// worktree마다 묶는다.
pub fn places(frame: &Frame) -> Vec<Group<'_>> {
    gather(frame.rows.iter().map(|r| (Unit::place(&r.usage.key), Piece::all(r))))
}

pub fn find<'a>(frame: &'a Frame, unit: &Unit) -> Option<Group<'a>> {
    let all = match unit {
        Unit::Place(_) | Unit::Loose => places(frame),
        Unit::Program(_) => groups(frame, Lens::Program),
        _ => groups(frame, Lens::Work),
    };
    all.into_iter().find(|g| g.unit == *unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 기록의_묶음을_알아보는_단위로_모은다() {
        let of = |kind, place: &str, name: &str| {
            let u = Unit::of(&Key { kind, place: place.into(), name: name.into() });
            u.name()
        };
        assert_eq!(of(Kind::Dev, "shop/fix-cart-0a1b2c", "api"), "fix-cart");
        assert_eq!(of(Kind::Agent, "shop/fix-cart-0a1b2c", "클로드 세션"), "클로드");
        assert_eq!(of(Kind::Agent, "", "클로드 세션"), "클로드");
        assert_eq!(of(Kind::App, "", "claude"), "클로드");
        assert_eq!(of(Kind::Dev, "", "Painter Python main.py"), "Painter");
        assert_eq!(of(Kind::Dev, "", "Python main.py"), "그 밖의 개발 작업");
        assert_eq!(of(Kind::System, "", "화면 합성(dwm)"), "Windows");
        assert_eq!(of(Kind::System, "", "Windows 보안 검사"), "Windows 보안 검사");
        assert_eq!(of(Kind::System, "", DOCKER_SELF), of(Kind::Docker, "shop", "redis"));
        assert_eq!(of(Kind::App, bank::PLACE, "IPinside"), bank::PLACE);
        // 여섯 글자라도 16진수가 아니면 이름의 일부다.
        assert_eq!(short("shop/new-search"), "new-search");
    }

    #[test]
    fn 개발_작업을_하는_일로_나눈다() {
        for (name, want) in [
            ("web Vite", Unit::Server),
            ("api Node main.ts", Unit::Server),
            ("pnpm dev:web", Unit::Server),
            ("web Vite 빌드", Unit::Check),
            ("web corepack storybook", Unit::Server),
            ("web corepack build:dev", Unit::Check),
            ("web Node eslint.js", Unit::Check),
            ("타입 서버", Unit::Check),
            ("cargo build", Unit::Check),
            ("Node 스크립트", Unit::Tool),
        ] {
            assert_eq!(task(name), want, "{name}");
        }
    }

    #[test]
    fn 프로그램별로는_세션의_클로드와_보조_프로그램을_나누고_합계를_지킨다() {
        let child = |name: &str, mem| Child {
            id: moonlet::sample::ProcId { pid: mem as u32, created: 1 },
            name: name.into(),
            cpu: 1.0,
            mem,
            io: 0.0,
            gpu: 0.0,
            vram: 0,
            ports: Vec::new(),
            priority: 8,
        };
        let row = |kind, place: &str, name: &str, procs: Vec<Child>| Row {
            usage: Usage {
                key: Key { kind, place: place.into(), name: name.into() },
                cpu: procs.len() as f64,
                mem: procs.iter().map(|c| c.mem).sum(),
                procs: procs.len() as u32,
                ..Usage::default()
            },
            usual: None,
            procs,
            more: Default::default(),
        };
        let mut frame = Frame {
            rows: vec![
                row(Kind::App, "", "claude", vec![child("claude.exe", 3), child("helper.exe", 1)]),
                row(Kind::Agent, "shop/a", "클로드 세션", vec![child("claude.exe", 50), child("node.exe", 20)]),
                row(Kind::Dev, "shop/a", "web Vite", vec![child("node.exe", 7)]),
            ],
            ..Frame::default()
        };
        frame.totals.mem_used = 100;
        frame.rates.kernel = 15;
        let mem = |lens, unit: &Unit| groups(&frame, lens).iter().find(|g| g.unit == *unit).map(|g| g.sum.mem);
        assert_eq!(mem(Lens::Program, &Unit::Program(CLAUDE.into())), Some(54));
        assert_eq!(mem(Lens::Program, &Unit::Program(NODE.into())), Some(27));
        assert_eq!(mem(Lens::Work, &Unit::Claude), Some(74));
        assert_eq!(mem(Lens::Work, &Unit::Server), Some(7));
        for lens in [Lens::Program, Lens::Work] {
            assert_eq!(groups(&frame, lens).iter().map(|g| g.sum.mem).sum::<u64>(), 100);
        }
        assert_eq!(frame.outside_parts().map(|(_, v)| v), [15, 0, 4]);
        // worktree로 묶으면 세션도 그 안에 든다.
        assert_eq!(find(&frame, &Unit::Place("shop/a".into())).unwrap().sum.mem, 77);
    }
}
