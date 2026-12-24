//! 평소와 다른 일을 찾는다. 잠깐 튄 것은 넘기고 이어진 것만 남긴다.

use std::collections::{HashMap, HashSet, VecDeque};

use anyhow::Result;

use crate::drive::Drive;
use crate::group::{Key, Kind, Usage};
use crate::store::{Baseline, Event, Store, What, mb};
use crate::usual::Usual;

const HOLD_SECS: i64 = 60;
const GROWTH_WINDOW: usize = 30;
const MB: f64 = 1_048_576.0;

#[derive(Default)]
struct Watch {
    since: Option<i64>,
    calm_since: Option<i64>,
    open: Option<Open>,
}

struct Open {
    id: i64,
    peak: f64,
}

/// 한 가지 값에 대한 판단. `over`는 이상, `calm`은 확실히 정상이다. 그 사이면 지금 상태를 유지한다.
struct Reading {
    value: f64,
    over: bool,
    calm: bool,
    usual_hi: Option<f64>,
}

/// 이 안에 또 다시 시작되면 새 일로 적지 않고 앞의 것에 잇는다.
const RESTART_GAP_SECS: i64 = 600;

struct Restarts {
    count: i64,
    /// 마지막으로 남긴 일과 그 시각.
    last: Option<(i64, i64)>,
}

#[derive(Default)]
pub struct Detector {
    watches: HashMap<(Option<Key>, What), Watch>,
    /// 분마다의 메모리(MB). 계속 느는지 볼 때 쓴다.
    memory: HashMap<Key, VecDeque<f64>>,
    restarts: HashMap<Key, Restarts>,
    /// 거의 찬 드라이브마다 남긴 일과 가장 적었을 때 남은 GB.
    full: HashMap<String, (i64, f64)>,
}

impl Detector {
    /// 지금 진행 중인 일이 있는 묶음.
    pub fn odd(&self) -> HashSet<&Key> {
        self.watches.iter().filter(|(_, w)| w.open.is_some()).filter_map(|((k, _), _)| k.as_ref()).collect()
    }

    pub fn busy(&self) -> bool {
        self.watches.values().any(|w| w.open.is_some())
    }

    /// 최근 1분을 평균 낸 값으로 부른다.
    pub fn step(&mut self, store: &mut Store, t: i64, pc: (f64, f64), items: &[Usage], usual: &Usual) -> Result<()> {
        let (cpu, mem_pct) = pc;
        let read = |value: f64, over: f64, calm: f64| Reading {
            value,
            over: value >= over,
            calm: value < calm,
            usual_hi: None,
        };
        let who = |by: fn(&Usage) -> f64, show: fn(f64) -> String| {
            let mut top: Vec<&Usage> = items.iter().collect();
            top.sort_by(|a, b| by(b).total_cmp(&by(a)));
            let names = top.iter().take(3).map(|u| format!("{} {}", u.key.title(), show(by(u))));
            names.collect::<Vec<_>>().join(", ")
        };
        let by_cpu = who(|u| u.cpu, |v| format!("{v:.0}%"));
        let by_mem = who(|u| u.mem as f64, |v| format!("{:.1}GB", v / MB / 1024.0));
        self.judge(store, t, None, What::PcCpu, read(cpu, 85.0, 70.0), Some(&by_cpu))?;
        self.judge(store, t, None, What::PcMemory, read(mem_pct, 90.0, 86.0), Some(&by_mem))?;

        for u in items {
            let Some(b) = usual.of(&u.key) else { continue };
            for (what, r) in readings(u, &b) {
                self.judge(store, t, Some(&u.key), what, r, None)?;
            }
        }
        // 끝난 작업의 일은 그대로 닫는다.
        let alive: HashSet<&Key> = items.iter().map(|u| &u.key).collect();
        for ((key, _), w) in &mut self.watches {
            if key.as_ref().is_some_and(|k| !alive.contains(k))
                && let Some(o) = w.open.take()
            {
                store.update_event(o.id, o.peak, None, Some(t))?;
            }
        }
        self.watches.retain(|(k, _), _| k.as_ref().is_none_or(|k| alive.contains(k)));
        self.memory.retain(|k, _| alive.contains(k));
        Ok(())
    }

    fn judge(
        &mut self, store: &mut Store, t: i64, key: Option<&Key>, what: What, r: Reading, who: Option<&str>,
    ) -> Result<()> {
        let w = self.watches.entry((key.cloned(), what)).or_default();
        if let Some(o) = &mut w.open {
            let higher = r.value > o.peak;
            o.peak = o.peak.max(r.value);
            w.calm_since = if r.calm { Some(w.calm_since.unwrap_or(t)) } else { None };
            let end = w.calm_since.filter(|s| t - s >= HOLD_SECS);
            if higher || end.is_some() {
                store.update_event(o.id, o.peak, who.filter(|_| higher), end)?;
            }
            if end.is_some() {
                *w = Watch::default();
            }
        } else if r.over {
            let since = *w.since.get_or_insert(t);
            if t - since >= HOLD_SECS {
                let id = store.open_event(&Event {
                    item: key.cloned(),
                    what,
                    start: since,
                    end: None,
                    usual_hi: r.usual_hi,
                    first: r.value,
                    peak: r.value,
                    who: who.map(str::to_owned),
                })?;
                w.open = Some(Open { id, peak: r.value });
                w.calm_since = None;
            }
        } else {
            w.since = None;
        }
        Ok(())
    }

    /// 1분마다 한 번. 30분 내내 늘기만 했으면 평소를 몰라도 이상으로 본다.
    pub fn minute(&mut self, store: &mut Store, t: i64, items: &[(Key, f64)]) -> Result<()> {
        for (key, mem) in items {
            let h = self.memory.entry(key.clone()).or_default();
            h.push_back(*mem);
            if h.len() > GROWTH_WINDOW {
                h.pop_front();
            }
            let (growing, calm, first) = growth(h.make_contiguous());
            let r = Reading { value: *mem, over: growing, calm, usual_hi: None };
            let opened = self.watches.get(&(Some(key.clone()), What::Growing)).is_some_and(|w| w.open.is_some());
            if growing && !opened {
                // 이미 30분을 지켜봤으므로 더 기다리지 않고, 시작도 그때로 적는다.
                let start = t - GROWTH_WINDOW as i64 * 60;
                let id = store.open_event(&Event {
                    item: Some(key.clone()),
                    what: What::Growing,
                    start,
                    end: None,
                    usual_hi: None,
                    first,
                    peak: *mem,
                    who: None,
                })?;
                let w = self.watches.entry((Some(key.clone()), What::Growing)).or_default();
                w.open = Some(Open { id, peak: *mem });
            } else if opened {
                self.judge(store, t, Some(key), What::Growing, r, None)?;
            }
        }
        Ok(())
    }

    pub fn space(&mut self, store: &mut Store, t: i64, drives: &[Drive]) -> Result<()> {
        for d in drives {
            let free = d.free_gb();
            match self.full.get_mut(&d.name) {
                None if d.low() => {
                    let id = store.open_event(&Event {
                        item: None,
                        what: What::Space,
                        start: t,
                        end: None,
                        usual_hi: None,
                        first: free,
                        peak: free,
                        who: Some(d.name.clone()),
                    })?;
                    self.full.insert(d.name.clone(), (id, free));
                }
                None => {}
                Some((id, least)) => {
                    let less = free < *least;
                    *least = least.min(free);
                    // 경계에서 오르내릴 때마다 새 일이 되지 않게 조금 더 비워져야 닫는다.
                    let end = (!d.low() && free > *least + 2.0).then_some(t);
                    if less || end.is_some() {
                        store.update_event(*id, *least, None, end)?;
                    }
                    if end.is_some() {
                        self.full.remove(&d.name);
                    }
                }
            }
        }
        Ok(())
    }

    pub fn restarted(&mut self, store: &mut Store, t: i64, counts: &[(Key, i64)]) -> Result<()> {
        for (key, n) in counts {
            let Some(r) = self.restarts.get_mut(key) else {
                self.restarts.insert(key.clone(), Restarts { count: *n, last: None });
                continue;
            };
            let old = std::mem::replace(&mut r.count, *n);
            if *n <= old {
                continue;
            }
            let id = match r.last.filter(|(_, at)| t - at <= RESTART_GAP_SECS) {
                Some((id, _)) => {
                    store.update_event(id, *n as f64, None, Some(t))?;
                    id
                }
                None => store.open_event(&Event {
                    item: Some(key.clone()),
                    what: What::Restarted,
                    start: t,
                    end: Some(t),
                    usual_hi: None,
                    first: old as f64,
                    peak: *n as f64,
                    who: None,
                })?,
            };
            r.last = Some((id, t));
        }
        Ok(())
    }
}

/// 평소보다 눈에 띄게 많이 쓰는 것. 화면이 색을 정할 때 기록과 같은 기준을 쓴다.
pub fn odd(u: &Usage, b: &Baseline) -> Vec<What> {
    readings(u, b).into_iter().filter(|(_, r)| r.over).map(|(w, _)| w).collect()
}

fn readings(u: &Usage, b: &Baseline) -> Vec<(What, Reading)> {
    // 평소의 몇 배인지와 실제로 큰 차이인지를 함께 본다. 0.1%가 0.5%가 된 것은 이상이 아니다.
    let check = |value: f64, hi: f64, times: f64, least: f64| Reading {
        value,
        over: value > hi * times && value - hi > least,
        calm: value < hi * 1.1 + least / 4.0,
        usual_hi: Some(hi),
    };
    let mut out =
        vec![(What::Cpu, check(u.cpu, b.cpu.hi, 1.5, 5.0)), (What::Memory, check(mb(u.mem), b.mem.hi, 1.25, 512.0))];
    // 서비스 컨테이너의 통신과 디스크가 갑자기 늘면 앱이 잘못 호출한 것일 수 있다.
    if u.key.kind == Kind::Docker {
        out.push((What::Net, check(u.net, b.net.hi, 3.0, 0.5 * MB)));
        out.push((What::Io, check(u.io, b.io.hi, 3.0, 2.0 * MB)));
    }
    out
}

/// 5분씩 여섯 토막의 평균이 매번 늘었는가. (이상, 정상, 처음 값)
fn growth(h: &[f64]) -> (bool, bool, f64) {
    let means: Vec<f64> = h.chunks(5).map(|c| c.iter().sum::<f64>() / c.len() as f64).collect();
    let (Some(first), Some(last)) = (means.first(), means.last()) else {
        return (false, true, 0.0);
    };
    let rising = means.windows(2).all(|w| w[1] > w[0] + 10.0);
    let grown = h.len() == GROWTH_WINDOW && rising && last - first > 512.0 && *last > first * 1.3;
    // 최근 10분 동안 거의 늘지 않으면 멈춘 것으로 본다.
    let calm = means.len() < 3 || last - means[means.len() - 3] < 20.0;
    (grown, calm, *first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Minute, TotalMinute, now};
    use rusqlite::Connection;

    fn key(name: &str) -> Key {
        Key { kind: Kind::Dev, place: "repo/a".into(), name: name.into() }
    }

    fn usage(k: &Key, cpu: f64, mem_mb: f64) -> Usage {
        Usage { key: k.clone(), cpu, mem: (mem_mb * MB) as u64, procs: 1, ..Default::default() }
    }

    /// 두 시간 동안 CPU 2%, 메모리 1000MB를 쓴 기록.
    fn store_with(k: &Key) -> Store {
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        for i in 0..120 {
            let m = Minute { cpu: 2.0, cpu_max: 3.0, mem: 1000.0, mem_max: 1000.0, procs: 1, ..Default::default() };
            s.put_minute(now() - 20_000 + i * 60, &TotalMinute::default(), &[(k.clone(), m)]).unwrap();
        }
        s
    }

    fn kinds(s: &Store) -> Vec<(What, bool)> {
        s.events(0, i64::MAX).unwrap().iter().map(|e| (e.what, e.end.is_some())).collect()
    }

    #[test]
    fn 평소보다_오래_많이_쓰면_남기고_가라앉으면_닫는다() {
        let k = key("web Vite");
        let mut s = store_with(&k);
        let usual = Usual::learn(&s).unwrap();
        let mut d = Detector::default();
        let t = now();
        for i in 0..5 {
            d.step(&mut s, t + i * 10, (30.0, 50.0), &[usage(&k, 40.0, 1000.0)], &usual).unwrap();
        }
        assert!(kinds(&s).is_empty(), "1분이 안 됐으면 아직 남기지 않는다");
        for i in 5..9 {
            d.step(&mut s, t + i * 10, (30.0, 50.0), &[usage(&k, 40.0, 1000.0)], &usual).unwrap();
        }
        assert_eq!(kinds(&s), [(What::Cpu, false)]);
        for i in 9..18 {
            d.step(&mut s, t + i * 10, (5.0, 50.0), &[usage(&k, 2.0, 1000.0)], &usual).unwrap();
        }
        assert_eq!(kinds(&s), [(What::Cpu, true)]);
    }

    #[test]
    fn 새_worktree는_다른_worktree의_같은_작업과_비교한다() {
        let s = store_with(&key("web Vite"));
        let usual = Usual::learn(&s).unwrap();
        let other = Key { place: "repo/b".into(), ..key("web Vite") };
        assert!(usual.of(&other).is_some_and(|b| b.borrowed));
        assert!(usual.of(&key("처음 보는 작업")).is_none());
    }

    #[test]
    fn 계속_늘기만_하면_평소를_몰라도_찾고_평소로_배우지_않는다() {
        let k = key("api Node main.ts");
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut d = Detector::default();
        let t0 = now() - 90 * 60;
        for i in 0..90 {
            let mem = 1000.0 + i as f64 * 60.0;
            let m = Minute { cpu: 1.0, mem, mem_max: mem, procs: 1, ..Default::default() };
            s.put_minute(t0 + i * 60, &TotalMinute::default(), &[(k.clone(), m)]).unwrap();
            d.minute(&mut s, t0 + i * 60, &[(k.clone(), mem)]).unwrap();
        }
        assert_eq!(kinds(&s), [(What::Growing, false)]);
        assert!(Usual::learn(&s).unwrap().of(&k).is_none());
    }

    #[test]
    fn 여러_worktree의_같은_1분을_여러_번_세지_않는다() {
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        for i in 0..5 {
            let items: Vec<_> =
                (0..20).map(|n| (Key { place: format!("repo/{n}"), ..key("web Vite") }, Minute::default())).collect();
            s.put_minute(now() - 600 + i * 60, &TotalMinute::default(), &items).unwrap();
        }
        assert!(Usual::learn(&s).unwrap().of(&key("web Vite")).is_none());
    }

    #[test]
    fn 컨테이너의_통신이_갑자기_늘면_남긴다() {
        let k = Key { kind: Kind::Docker, ..key("eventhubs") };
        let mut s = store_with(&k);
        let usual = Usual::learn(&s).unwrap();
        let mut d = Detector::default();
        for i in 0..8 {
            let u = Usage { net: 5.0 * MB, ..usage(&k, 2.0, 1000.0) };
            d.step(&mut s, now() + i * 10, (30.0, 50.0), &[u], &usual).unwrap();
        }
        d.restarted(&mut s, now(), &[(k.clone(), 0)]).unwrap();
        d.restarted(&mut s, now(), &[(k.clone(), 1)]).unwrap();
        let mut got = kinds(&s);
        got.sort_by_key(|(w, _)| w.as_str());
        assert_eq!(got, [(What::Net, false), (What::Restarted, true)]);
    }

    #[test]
    fn 되풀이해서_다시_시작하는_컨테이너는_한_줄로_잇는다() {
        let k = Key { kind: Kind::Docker, ..key("api") };
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut d = Detector::default();
        for (t, n) in [(0, 2), (60, 3), (120, 4), (130, 4), (600, 6), (5000, 7)] {
            d.restarted(&mut s, t, &[(k.clone(), n)]).unwrap();
        }
        let got: Vec<_> = s.events(0, 9999).unwrap().iter().map(|e| (e.start, e.end, e.first, e.peak)).collect();
        assert_eq!(got, [(5000, Some(5000), 6.0, 7.0), (60, Some(600), 2.0, 6.0)]);
    }

    #[test]
    fn 드라이브가_거의_차면_남기고_비우면_닫는다() {
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut d = Detector::default();
        for (t, gb) in [(0, 20u64), (60, 9), (120, 4), (180, 8), (240, 30)] {
            let c = Drive { name: "C:".into(), free: gb << 30, total: 500 << 30 };
            d.space(&mut s, t, &[c]).unwrap();
        }
        let got: Vec<_> = s.events(0, 999).unwrap().iter().map(|e| (e.start, e.end, e.first, e.peak)).collect();
        assert_eq!(got, [(60, Some(240), 9.0, 4.0)]);
    }

    #[test]
    fn 일하지_않은_지_얼마나_됐는지_안다() {
        let k = key("web Vite");
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let t0 = (now() / 60 - 100) * 60;
        for i in 0..100 {
            let m = Minute { cpu: if i == 30 { 4.0 } else { 0.1 }, ..Default::default() };
            s.put_minute(t0 + i * 60, &TotalMinute::default(), &[(k.clone(), m)]).unwrap();
        }
        assert_eq!(s.quiet_since(&k, t0).unwrap(), Some(t0 + 31 * 60));
        // 다시 켠 뒤에는 앞에 켰을 때 일한 것을 세지 않는다.
        assert_eq!(s.quiet_since(&k, t0 + 50 * 60).unwrap(), Some(t0 + 50 * 60));
        assert_eq!(s.quiet_since(&key("없음"), t0).unwrap(), None);
    }

    #[test]
    fn 흔들리기만_하는_메모리는_누수가_아니다() {
        let k = key("web Vite");
        let mut s = Store::init(Connection::open_in_memory().unwrap()).unwrap();
        let mut d = Detector::default();
        for i in 0..120 {
            let mem = 2000.0 + 800.0 * f64::sin(i as f64 / 6.0);
            d.minute(&mut s, i * 60, &[(k.clone(), mem)]).unwrap();
        }
        assert!(kinds(&s).is_empty());
    }
}
