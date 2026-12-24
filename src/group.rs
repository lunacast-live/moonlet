//! 프로세스를 「사람이 알아보는 단위」로 묶는다.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::bank;
use crate::pdh::Gpus;
use crate::role::{self, Role};
use crate::sample::{Proc, ProcId, image_path};
use crate::store::More;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Dev,
    Agent,
    Docker,
    #[default]
    App,
    System,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Dev => "dev",
            Kind::Agent => "agent",
            Kind::Docker => "docker",
            Kind::App => "app",
            Kind::System => "system",
        }
    }

    pub fn parse(s: &str) -> Kind {
        match s {
            "dev" => Kind::Dev,
            "agent" => Kind::Agent,
            "docker" => Kind::Docker,
            "system" => Kind::System,
            _ => Kind::App,
        }
    }
}

/// 도커 컨테이너를 뺀 가상 머신과 Docker Desktop. 컨테이너 값은 여기서 뺀다.
pub const DOCKER_SELF: &str = "도커와 WSL";

/// 기록에서 묶음을 알아보는 이름. PID는 들어가지 않는다.
#[derive(Clone, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    /// worktree나 저장소. 은행 보안 프로그램도 한곳에 모은다. 다른 앱과 시스템은 비어 있다.
    pub place: String,
    pub name: String,
}

impl Key {
    pub fn title(&self) -> String {
        if self.place.is_empty() { self.name.clone() } else { format!("{} {}", self.place, self.name) }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub key: Key,
    pub cpu: f64,
    pub mem: u64,
    /// 초당 읽고 쓴 바이트.
    pub io: f64,
    /// 초당 주고받은 바이트. 컨테이너만 안다.
    pub net: f64,
    pub procs: u32,
    /// 가장 바쁜 엔진의 사용률. 컨테이너는 모른다.
    #[serde(default)]
    pub gpu: f64,
    #[serde(default)]
    pub vram: u64,
}

struct Meta {
    role: Role,
    place: String,
    package: Option<String>,
    windows: bool,
    bank: Option<&'static str>,
}

#[derive(Default)]
pub struct Grouper {
    metas: HashMap<ProcId, Meta>,
}

impl Grouper {
    pub fn group(&mut self, procs: &[Proc]) -> Result<Vec<Usage>> {
        let keys = self.keys(procs)?;
        Ok(sum(procs, &keys, &Gpus::default()))
    }

    /// 프로세스마다 속한 묶음. 순서는 `procs`와 같다.
    pub fn keys(&mut self, procs: &[Proc]) -> Result<Vec<Key>> {
        self.learn(procs)?;
        let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.id.pid, p)).collect();
        Ok(procs.iter().map(|p| self.key(p, &by_pid)).collect())
    }

    /// 새로 생긴 프로세스의 명령줄과 작업 폴더만 읽고, 끝난 것은 지운다.
    fn learn(&mut self, procs: &[Proc]) -> Result<()> {
        let alive: std::collections::HashSet<ProcId> = procs.iter().map(|p| p.id).collect();
        self.metas.retain(|id, _| alive.contains(id));
        let fresh: Vec<&Proc> = procs.iter().filter(|p| !self.metas.contains_key(&p.id)).collect();
        if fresh.is_empty() {
            return Ok(());
        }
        let pids: Vec<Pid> = fresh.iter().map(|p| Pid::from_u32(p.id.pid)).collect();
        let what = ProcessRefreshKind::nothing()
            .with_exe(UpdateKind::Always)
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .without_tasks();
        // 명령줄 원문이 메모리에 남지 않도록 이 함수 안에서만 쓰고 버린다.
        let mut system = System::new()?;
        system.refresh_processes_specifics(ProcessesToUpdate::Some(&pids), true, what);
        for p in fresh {
            let found = system.process(Pid::from_u32(p.id.pid));
            let args: Vec<String> =
                found.map(|f| f.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect()).unwrap_or_default();
            let exe = found.and_then(|f| f.exe());
            let role = role::role(&p.name, exe, &args);
            // 작업 폴더를 못 읽으면 실행한 스크립트의 위치로 짐작한다.
            let dir: Option<PathBuf> = found.and_then(|f| f.cwd().map(PathBuf::from)).or_else(|| {
                let script = args.iter().skip(1).map(PathBuf::from).find(|a| a.is_absolute())?;
                script.parent().map(PathBuf::from)
            });
            let named = matches!(role, Role::Task(_) | Role::Agent);
            let place = dir.as_deref().filter(|_| named).and_then(role::place);
            let package = match (&dir, &role) {
                (Some(d), Role::Task(_)) => role::owner(d, &args, place.as_ref()),
                _ => None,
            };
            let path = image_path(p.id.pid).unwrap_or_default().to_lowercase();
            // 위치가 없는 것은 커널이 만든 프로세스다. Defender는 Windows 폴더 밖에 있다.
            let windows = !path.contains('\\') || in_windows(&path) || path.contains(r"\windows defender");
            let bank = bank::product(&path);
            let place = place.map_or_else(String::new, |at| at.label);
            self.metas.insert(p.id, Meta { role, place, package, windows, bank });
        }
        Ok(())
    }

    fn key(&self, p: &Proc, by_pid: &HashMap<u32, &Proc>) -> Key {
        // 자기 자신부터 조상까지. PID가 다시 쓰였으면 부모가 자식보다 늦게 생겼으므로 끊는다.
        let mut chain = vec![p];
        while chain.len() < 32 {
            let last = chain[chain.len() - 1];
            match by_pid.get(&last.parent_pid) {
                Some(up) if up.id.created <= last.id.created && up.id != last.id => chain.push(up),
                _ => break,
            }
        }
        let meta = |q: &Proc| self.metas.get(&q.id);

        // 세션에 딸린 보조 프로그램은 셸을 거치지 않고 바로 이어진다.
        for q in &chain {
            match meta(q).map(|m| &m.role) {
                Some(Role::Shell) => break,
                Some(Role::Agent) => return self.agent(q),
                _ => {}
            }
        }
        for q in &chain {
            let Some(m) = meta(q) else { continue };
            match &m.role {
                Role::Task(task) => {
                    let name = match &m.package {
                        Some(pkg) => format!("{pkg} {task}"),
                        None => task.clone(),
                    };
                    return Key { kind: Kind::Dev, place: m.place.clone(), name };
                }
                Role::Agent => return self.agent(q),
                _ => {}
            }
        }
        let banking = |q: &Proc| {
            let name = meta(q)?.bank?;
            Some(Key { kind: Kind::App, place: bank::PLACE.into(), name: name.into() })
        };
        if let Some(key) = banking(p) {
            return key;
        }
        let lower = p.name.to_ascii_lowercase();
        if ["vmmem", "com.docker", "docker desktop", "wslservice", "wslhost"].iter().any(|n| lower.starts_with(n)) {
            return Key { kind: Kind::System, place: String::new(), name: DOCKER_SELF.into() };
        }
        // 개발 작업이 아니면 Windows 것이 아닌 가장 위 조상의 이름으로 묶는다.
        let own = |q: &&&Proc| meta(q).is_some_and(|m| !m.windows);
        match chain.iter().take_while(|q| q.id.pid != 4).filter(own).last() {
            // 은행 프로그램이 다른 폴더에서 띄운 것도 함께 묶는다.
            Some(top) => banking(top).unwrap_or_else(|| {
                let name = top.name.strip_suffix(".exe").unwrap_or(&top.name).to_owned();
                Key { kind: Kind::App, place: String::new(), name }
            }),
            None => Key { kind: Kind::System, place: String::new(), name: windows(&lower).into() },
        }
    }

    fn agent(&self, q: &Proc) -> Key {
        let place = self.metas.get(&q.id).map(|m| m.place.clone()).unwrap_or_default();
        Key { kind: Kind::Agent, place, name: "클로드 세션".into() }
    }
}

pub fn sum(procs: &[Proc], keys: &[Key], gpus: &Gpus) -> Vec<Usage> {
    let mut out: HashMap<&Key, Usage> = HashMap::new();
    let mut pids: HashMap<&Key, Vec<u32>> = HashMap::new();
    for (p, key) in procs.iter().zip(keys) {
        pids.entry(key).or_default().push(p.id.pid);
        let u = out.entry(key).or_insert_with(|| Usage { key: key.clone(), ..Default::default() });
        u.cpu += p.cpu;
        u.mem += p.mem;
        u.io += p.io;
        u.procs += 1;
    }
    for (key, u) in &mut out {
        (u.gpu, u.vram) = gpus.of(pids[key].iter().copied());
    }
    out.into_values().collect()
}

/// 묶음마다 연 포트와 켜진 시각.
pub fn more(procs: &[Proc], keys: &[Key], ports: &HashMap<u32, Vec<u16>>) -> HashMap<Key, More> {
    let mut out: HashMap<Key, More> = HashMap::new();
    for (p, key) in procs.iter().zip(keys) {
        let m = out.entry(key.clone()).or_default();
        m.ports.extend(ports.get(&p.id.pid).into_iter().flatten());
        // 커널이 만든 것은 켜진 시각이 0이다.
        let started = Some(p.id.started()).filter(|t| *t > 0);
        m.started = m.started.into_iter().chain(started).min();
    }
    for m in out.values_mut() {
        m.ports.sort_unstable();
        m.ports.dedup();
    }
    out
}

/// `\device\harddiskvolume3\windows\...`처럼 볼륨 바로 아래의 Windows 폴더인가.
fn in_windows(path: &str) -> bool {
    path.split('\\').nth(3) == Some("windows")
}

/// Windows 가운데 따로 봐야 원인을 알 수 있는 것만 나눈다.
fn windows(name: &str) -> &'static str {
    match name.strip_suffix(".exe").unwrap_or(name) {
        "msmpeng" | "mpdefendercoreservice" | "nissrv" | "mpcmdrun" => "Windows 보안 검사",
        "searchindexer" | "searchprotocolhost" | "searchfilterhost" | "searchhost" => "Windows 검색",
        "tiworker" | "trustedinstaller" | "mousocoreworker" | "usoclient" => "Windows 업데이트",
        "taskmgr" => "작업 관리자",
        "system" => "Windows 커널",
        "dwm" => "화면 합성(dwm)",
        "explorer" => "탐색기",
        "memory compression" => "압축된 메모리",
        _ => "Windows",
    }
}
