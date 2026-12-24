//! 같은 프로그램이 켜지자마자 꺼지고 다시 켜지는 일을 찾는다.
//!
//! CPU를 거의 쓰지 않아 사용량으로는 드러나지 않는다. 0.1초 만에 꺼지는 것은 2초마다 읽는 목록에 가끔만
//! 걸리므로 두 단계로 본다. 평소에는 이미 읽은 목록을 앞의 것과 비교하기만 하고, 한동안 드문드문 보인
//! 것만 짧게 촘촘히 세어 확인한다.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use anyhow::Result;

use crate::group::{Key, Kind};
use crate::role::{self, Role};
use crate::sample::{self, Proc, ProcId};
use crate::store::{Event, Store, What};

/// 이만큼 이어져야 알린다. 설치나 빌드처럼 잠깐 몰리는 일을 거른다.
const WINDOW_SECS: i64 = 600;
/// 그동안 이만큼 보였고, 몇 분에 걸쳐 흩어져 있으면 세어 본다.
const LEAST_SEEN: usize = 5;
const LEAST_MINUTES: usize = 3;
/// 세어 봤더니 아니었던 것은 한동안 다시 세지 않는다.
const RETRY_SECS: i64 = 1800;
/// 알린 뒤 이만큼 보이지 않으면 끝났는지 다시 세어 본다.
const QUIET_SECS: i64 = 180;
const PROBE_SECS: u32 = 10;
/// 1분에 이만큼은 켜졌다 꺼져야 반복이다.
const LEAST_RATE: u32 = 10;

/// 누가 무엇을 켰는가. 부모가 바뀌면 다른 일로 본다.
type Pair = (ProcId, String);
/// 부모와 이름을 받아 1분에 몇 번 켜졌다 꺼지는지 알려 준다.
type Probe = fn(u32, &str) -> Receiver<u32>;

struct Track {
    key: Key,
    since: i64,
    last: i64,
    seen: VecDeque<i64>,
    asked: Option<i64>,
    asking: Option<Receiver<u32>>,
    /// 남긴 사건과 1분 최고 횟수.
    open: Option<(i64, u32)>,
}

pub struct Churn {
    before: Option<HashSet<ProcId>>,
    tracks: HashMap<Pair, Track>,
    checked: i64,
    probe: Probe,
}

impl Default for Churn {
    fn default() -> Self {
        Self { before: None, tracks: HashMap::new(), checked: 0, probe }
    }
}

impl Churn {
    /// 표본이 끊겼다. 그 사이에 켜진 것을 한꺼번에 새것으로 세지 않는다.
    pub fn skip(&mut self) {
        self.before = None;
    }

    /// `keys`는 `procs`와 순서가 같다.
    pub fn step(&mut self, store: &mut Store, t: i64, procs: &[Proc], keys: &[Key]) -> Result<()> {
        let now: HashSet<ProcId> = procs.iter().map(|p| p.id).collect();
        let Some(before) = self.before.replace(now) else { return Ok(()) };
        let fresh: Vec<(&Proc, &Key)> = procs.iter().zip(keys).filter(|(p, _)| !before.contains(&p.id)).collect();
        if !fresh.is_empty() {
            let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.id.pid, p)).collect();
            for (p, key) in fresh {
                let parent = by_pid.get(&p.parent_pid).filter(|up| up.id.created <= p.id.created);
                if let Some(up) = parent.filter(|up| counts(up, p, key)) {
                    let track = self.tracks.entry((up.id, p.name.clone())).or_insert_with(|| Track {
                        key: key.clone(),
                        since: t,
                        last: t,
                        seen: VecDeque::new(),
                        asked: None,
                        asking: None,
                        open: None,
                    });
                    track.last = t;
                    track.seen.push_back(t);
                }
            }
        }
        if t / 60 != self.checked {
            self.checked = t / 60;
            for ((parent, name), track) in &mut self.tracks {
                track.judge(store, t, parent.pid, name, self.probe)?;
            }
            self.tracks.retain(|_, k| k.open.is_some() || k.asking.is_some() || !k.seen.is_empty());
        }
        Ok(())
    }
}

impl Track {
    /// 1분마다 한 번.
    fn judge(&mut self, store: &mut Store, t: i64, parent: u32, name: &str, probe: Probe) -> Result<()> {
        while self.seen.front().is_some_and(|s| *s < t - WINDOW_SECS) {
            self.seen.pop_front();
        }
        let answer = self.asking.as_ref().map(Receiver::try_recv);
        match answer {
            Some(Err(TryRecvError::Empty)) => {}
            Some(Err(TryRecvError::Disconnected)) => self.asking = None,
            Some(Ok(rate)) => {
                self.asking = None;
                self.decide(store, t, name, rate)?;
            }
            None if self.due(t) => {
                self.asked = Some(t);
                self.asking = Some(probe(parent, name));
            }
            None => {}
        }
        Ok(())
    }

    fn due(&self, t: i64) -> bool {
        if self.open.is_some() {
            return t - self.last >= QUIET_SECS;
        }
        let minutes: HashSet<i64> = self.seen.iter().map(|s| s / 60).collect();
        t - self.since >= WINDOW_SECS
            && self.seen.len() >= LEAST_SEEN
            && minutes.len() >= LEAST_MINUTES
            && self.asked.is_none_or(|a| t - a >= RETRY_SECS)
    }

    fn decide(&mut self, store: &mut Store, t: i64, name: &str, rate: u32) -> Result<()> {
        let going = rate >= LEAST_RATE;
        match self.open {
            Some((id, peak)) => {
                let end = (!going).then_some(self.last);
                let peak = peak.max(rate);
                store.update_event(id, f64::from(peak), None, end)?;
                self.open = going.then_some((id, peak));
                if going {
                    self.last = t;
                }
            }
            None if going => {
                let id = store.open_event(&Event {
                    item: Some(self.key.clone()),
                    what: What::Relaunched,
                    start: self.since,
                    end: None,
                    usual_hi: None,
                    first: f64::from(rate),
                    peak: f64::from(rate),
                    who: Some(name.strip_suffix(".exe").unwrap_or(name).to_owned()),
                })?;
                self.open = Some((id, rate));
            }
            None => {}
        }
        Ok(())
    }
}

/// 세는 동안에도 기록이 멈추지 않게 따로 돈다.
fn probe(parent: u32, name: &str) -> Receiver<u32> {
    let (tell, answer) = channel();
    let name = name.to_owned();
    std::thread::spawn(move || {
        if let Ok(n) = sample::count_brief(parent, &name, Duration::from_secs(PROBE_SECS.into())) {
            let _ = tell.send(n * 60 / PROBE_SECS);
        }
    });
    answer
}

/// 개발 도구와 코딩 에이전트, 셸은 짧은 프로그램을 쉬지 않고 켜는 것이 정상이다. `docker` 명령은 도커가
/// 켜져 있는 동안 여러 프로그램이 상태를 물으려고 계속 부른다.
fn counts(parent: &Proc, child: &Proc, key: &Key) -> bool {
    let lower = parent.name.to_ascii_lowercase();
    matches!(key.kind, Kind::App | Kind::System)
        && !child.name.eq_ignore_ascii_case("docker.exe")
        && !["claude.exe", "cmd.exe"].contains(&lower.as_str())
        && role::role(&parent.name, None, &[]) == Role::None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    const START: i64 = 1_700_000_040;

    fn says(rate: u32) -> Receiver<u32> {
        let (tell, answer) = channel();
        tell.send(rate).unwrap();
        answer
    }

    fn proc(pid: u32, parent: u32, name: &str) -> Proc {
        let id = ProcId { pid, created: i64::from(pid) };
        Proc { id, parent_pid: parent, name: name.into(), cpu: 0.0, mem: 0, io: 0.0, priority: 8 }
    }

    struct Pc {
        store: Store,
        churn: Churn,
        t: i64,
        parent: &'static str,
        kind: Kind,
    }

    impl Pc {
        fn new(parent: &'static str, kind: Kind, probe: Probe) -> Self {
            let store = Store::init(Connection::open_in_memory().unwrap()).unwrap();
            Self { store, churn: Churn { probe, ..Default::default() }, t: START, parent, kind }
        }

        /// 2초마다 보되 `every`번에 한 번만 새로 켜진 것이 보인다.
        fn run(&mut self, minutes: i64, every: i64) {
            for n in 0..minutes * 30 {
                self.t += 2;
                let mut procs = vec![proc(10, 4, self.parent)];
                if every > 0 && n % every == 0 {
                    procs.push(proc((self.t - START) as u32 + 100, 10, "Helper.exe"));
                }
                let key = Key { kind: self.kind, place: String::new(), name: "Lights".into() };
                let keys = vec![key; procs.len()];
                self.churn.step(&mut self.store, self.t, &procs, &keys).unwrap();
            }
        }

        fn events(&self) -> Vec<Event> {
            self.store.events(0, i64::MAX).unwrap()
        }
    }

    #[test]
    fn 드문드문_보여도_세어_보고_남기고_멈추면_닫는다() {
        let mut pc = Pc::new("Lights.exe", Kind::App, |_, _| says(36));
        pc.run(9, 12);
        assert!(pc.events().is_empty(), "10분이 안 됐으면 아직 남기지 않는다");
        pc.run(5, 12);
        let all = pc.events();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].what, all[0].end, all[0].peak), (What::Relaunched, None, 36.0));
        assert_eq!(all[0].who.as_deref(), Some("Helper"));
        assert!(all[0].start <= START + 60);

        // 한동안 안 보여도 세어 보니 계속되면 닫지 않는다.
        pc.run(10, 0);
        assert_eq!(pc.events()[0].end, None);
        pc.churn.probe = |_, _| says(0);
        pc.run(10, 0);
        assert!(pc.events()[0].end.is_some());
        assert_eq!(pc.events().len(), 1);
    }

    #[test]
    fn 세어_보니_아니면_알리지_않는다() {
        let mut pc = Pc::new("Browser.exe", Kind::App, |_, _| says(0));
        pc.run(60, 12);
        assert!(pc.events().is_empty());
    }

    #[test]
    fn 잠깐_몰리거나_드물면_세지_않는다() {
        let never: Probe = |_, _| panic!("세지 않아야 한다");
        let mut pc = Pc::new("Setup.exe", Kind::App, never);
        pc.run(2, 1);
        pc.run(30, 0);
        let mut pc = Pc::new("Updater.exe", Kind::App, never);
        pc.run(60, 90);
        for (parent, kind) in [("bash.exe", Kind::App), ("claude.exe", Kind::App), ("cargo.exe", Kind::Dev)] {
            Pc::new(parent, kind, never).run(15, 1);
        }
    }

    #[test]
    fn 도커_명령을_되풀이해서_부르는_것은_정상이다() {
        let key = Key { kind: Kind::App, place: String::new(), name: "Docker Desktop".into() };
        let parent = proc(10, 4, "com.docker.backend.exe");
        assert!(!counts(&parent, &proc(11, 10, "docker.exe"), &key));
        assert!(counts(&parent, &proc(12, 10, "Helper.exe"), &key));
    }

    #[test]
    fn 짧게_켜졌다_꺼지는_것을_센다() {
        let me = std::process::id();
        let counting = std::thread::spawn(move || sample::count_brief(me, "cmd.exe", Duration::from_secs(3)).unwrap());
        std::thread::sleep(Duration::from_millis(500));
        for _ in 0..3 {
            // 0.1초쯤 켜져 있게 한다.
            let mut child = std::process::Command::new("cmd.exe")
                .args(["/c", "pause"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(120));
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert_eq!(counting.join().unwrap(), 3);
    }
}
