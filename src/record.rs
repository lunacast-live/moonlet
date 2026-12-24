//! 화면 없이 계속 도는 수집기.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use crate::away::Away;
use crate::churn::Churn;
use crate::detect::Detector;
use crate::docker;
use crate::drive;
use crate::group::{self, DOCKER_SELF, Grouper, Key, Kind, Usage};
use crate::pdh::{Counters, Rates};
use crate::port;
use crate::sample::{Sampler, Totals};
use crate::store::{self, Live, LiveItem, Minute, Store, TotalMinute, mb};
use crate::usual::Usual;

const TICK: Duration = Duration::from_secs(2);
/// 이 표본 수마다 지금 상태를 남긴다.
const LIVE_EVERY: u64 = 5;
/// 1분 평균을 낼 표본 수.
const MINUTE_TICKS: usize = 30;
/// 이만큼 안 보이면 끝난 것으로 본다. 도커 조회가 한두 번 빠져도 끊기지 않게 한다.
const GONE_AFTER: i64 = 40;

#[derive(Debug)]
pub struct AlreadyRunning;

impl std::fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("수집기가 이미 실행 중입니다")
    }
}

impl std::error::Error for AlreadyRunning {}

struct Frame {
    totals: Totals,
    usages: Vec<Usage>,
}

struct Run {
    id: i64,
    seen: i64,
    cpu_sec: f64,
    cpu_max: f64,
    mem_max: f64,
}

pub fn run() -> Result<()> {
    let dir = store::folder()?;
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::File::create(dir.join("record.lock"))?;
    if lock.try_lock().is_err() {
        return Err(AlreadyRunning.into());
    }

    let mut store = Store::create()?;
    store.close_leftovers()?;
    let containers = docker::watch()?;
    let mut sampler = Sampler::new();
    let mut grouper = Grouper::default();
    let mut counters = Counters::open().ok();
    let mut rates = Rates::default();
    let mut usual = Usual::learn(&store)?;
    let mut detector = Detector::default();
    let mut recent: VecDeque<Frame> = VecDeque::new();
    let mut runs: HashMap<Key, Run> = HashMap::new();
    let mut minute = Accumulator::default();
    let mut minute_at = store::now() / 60;
    let mut learned = Instant::now();
    let mut away = Away::default();
    let mut churn = Churn::default();
    let me = std::process::id();
    let mut drives = drive::drives();

    for n in 0u64.. {
        let began = Instant::now();
        let t = store::now();

        // 분이 바뀌면 지난 1분을 저장한다. 절전으로 건너뛴 분은 비워 둔다.
        if t / 60 != minute_at {
            if let Some((total, items)) = std::mem::take(&mut minute).finish() {
                store.put_minute(minute_at * 60, &total, &items)?;
                let mem: Vec<(Key, f64)> = items.iter().map(|(k, m)| (k.clone(), m.mem)).collect();
                detector.minute(&mut store, t, &mem)?;
                for r in runs.values() {
                    store.end_run(r.id, None, r.cpu_sec, r.cpu_max, r.mem_max)?;
                }
            }
            minute_at = t / 60;
            drives = drive::drives();
            detector.space(&mut store, t, &drives)?;
            if learned.elapsed() > Duration::from_secs(1800) {
                usual = Usual::learn(&store)?;
                store.prune()?;
                learned = Instant::now();
            }
        }

        away.step(&store, t)?;

        // GPU 카운터는 인스턴스가 많아 한 번 걸러 읽는다.
        if n.is_multiple_of(2) {
            match counters.as_mut().map(Counters::read) {
                Some(Ok(Some(r))) => rates = r,
                Some(Ok(None)) => {}
                _ => counters = Counters::open().ok(),
            }
        }

        let sampled = sampler.sample()?;
        let Some(sample) = sampled else {
            // 처음이거나 절전에서 깨어났다. 앞뒤를 이어 붙이지 않는다.
            recent.clear();
            churn.skip();
            std::thread::sleep(TICK);
            continue;
        };
        let keys = grouper.keys(&sample.procs)?;
        churn.step(&mut store, t, &sample.procs, &keys)?;
        let mut usages = group::sum(&sample.procs, &keys, &rates.gpus);
        let snapshot = containers.lock().map(|s| s.clone()).unwrap_or_default();
        let docker_on = snapshot.fresh();
        if docker_on {
            merge(&mut usages, &snapshot.usages);
            detector.restarted(&mut store, t, &snapshot.restarts)?;
        }
        let own = sample.procs.iter().find(|p| p.id.pid == me);
        minute.add(&sample.totals, &rates, &usages, own.map_or((0.0, 0), |p| (p.cpu, p.mem)));
        track(&mut store, &mut runs, t, &usages)?;

        // 이상한 동안에는 표본을 더 촘촘히 남긴다.
        if n.is_multiple_of(3) && (detector.busy() || sample.totals.cpu >= 85.0) {
            let odd = detector.odd();
            let keep: Vec<Usage> = usages.iter().filter(|u| u.cpu >= 2.0 || odd.contains(&u.key)).cloned().collect();
            store.put_detail(t, &keep)?;
        }

        recent.push_back(Frame { totals: sample.totals, usages });
        if recent.len() > MINUTE_TICKS {
            recent.pop_front();
        }
        if n.is_multiple_of(LIVE_EVERY) {
            let (totals, items) = average(recent.iter());
            if recent.len() == MINUTE_TICKS {
                let pct = totals.mem_used as f64 / totals.mem_total.max(1) as f64 * 100.0;
                detector.step(&mut store, t, (totals.cpu, pct), &items, &usual)?;
            }
            let (totals, mut items) = average(recent.iter().rev().take(LIVE_EVERY as usize));
            items.sort_by(|a, b| b.cpu.total_cmp(&a.cpu));
            // 못 읽어도 나머지는 남긴다.
            let ports = port::listening().unwrap_or_default();
            let mut more = group::more(&sample.procs, &keys, &ports);
            if docker_on {
                more.extend(snapshot.more);
            }
            for (key, m) in more.iter_mut().filter(|(k, _)| k.kind == Kind::Dev) {
                m.quiet = store.quiet_since(key, m.started.unwrap_or(t))?;
            }
            store.put_live(&Live {
                t,
                cpu: totals.cpu,
                mem_used: totals.mem_used,
                mem_total: totals.mem_total,
                gpu: rates.gpu,
                disk: rates.disk,
                disk_name: rates.disk_name.clone(),
                net: rates.net,
                docker: docker_on,
                commit_used: totals.commit_used,
                commit_total: totals.commit_total,
                drives: drives.clone(),
                items: items
                    .into_iter()
                    .map(|u| LiveItem {
                        usual: usual.of(&u.key),
                        more: more.remove(&u.key).unwrap_or_default(),
                        usage: u,
                    })
                    .collect(),
            })?;
        }
        std::thread::sleep(TICK.saturating_sub(began.elapsed()));
    }
    Ok(())
}

/// 컨테이너는 WSL 가상 머신 안에 있으므로 그 몫을 가상 머신에서 뺀다.
pub fn merge(usages: &mut Vec<Usage>, containers: &[Usage]) {
    let (cpu, mem) = containers.iter().fold((0.0, 0), |(c, m), u| (c + u.cpu, m + u.mem));
    if let Some(vm) = usages.iter_mut().find(|u| u.key.kind == Kind::System && u.key.name == DOCKER_SELF) {
        vm.cpu = (vm.cpu - cpu).max(0.0);
        vm.mem = vm.mem.saturating_sub(mem);
    }
    usages.extend(containers.iter().cloned());
}

/// 여러 표본의 평균. 그 사이에 끝난 것은 표본 전체로 나눠 작게 남는다.
fn average<'a>(frames: impl Iterator<Item = &'a Frame>) -> (Totals, Vec<Usage>) {
    let frames: Vec<&Frame> = frames.collect();
    let n = frames.len().max(1) as f64;
    let mut totals = Totals::default();
    let mut items: HashMap<&Key, (Usage, u64)> = HashMap::new();
    for f in &frames {
        totals.cpu += f.totals.cpu / n;
        totals.mem_used += (f.totals.mem_used as f64 / n) as u64;
        totals.mem_total = f.totals.mem_total;
        totals.commit_used += (f.totals.commit_used as f64 / n) as u64;
        totals.commit_total = f.totals.commit_total;
        for u in &f.usages {
            let (sum, count) =
                items.entry(&u.key).or_insert_with(|| (Usage { key: u.key.clone(), ..Default::default() }, 0));
            sum.cpu += u.cpu / n;
            sum.io += u.io / n;
            sum.net += u.net / n;
            sum.gpu += u.gpu / n;
            sum.vram += u.vram;
            sum.mem += u.mem;
            sum.procs = sum.procs.max(u.procs);
            *count += 1;
        }
    }
    let items = items.into_values().map(|(mut u, c)| {
        u.mem /= c.max(1);
        u.vram /= c.max(1);
        u
    });
    (totals, items.collect())
}

fn track(store: &mut Store, runs: &mut HashMap<Key, Run>, t: i64, usages: &[Usage]) -> Result<()> {
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    for u in usages.iter().filter(|u| matches!(u.key.kind, Kind::Dev | Kind::Docker)) {
        if !runs.contains_key(&u.key) {
            let id = store.start_run(&u.key, t)?;
            runs.insert(u.key.clone(), Run { id, seen: t, cpu_sec: 0.0, cpu_max: 0.0, mem_max: 0.0 });
        }
        let r = runs.get_mut(&u.key).context("방금 넣은 작업이 없습니다")?;
        r.seen = t;
        r.cpu_sec += u.cpu / 100.0 * cpus * TICK.as_secs_f64();
        r.cpu_max = r.cpu_max.max(u.cpu);
        r.mem_max = r.mem_max.max(mb(u.mem));
    }
    let gone: HashSet<Key> = runs.iter().filter(|(_, r)| t - r.seen > GONE_AFTER).map(|(k, _)| k.clone()).collect();
    for k in gone {
        if let Some(r) = runs.remove(&k) {
            store.end_run(r.id, Some(r.seen), r.cpu_sec, r.cpu_max, r.mem_max)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Accumulator {
    n: u32,
    total: TotalMinute,
    items: HashMap<Key, (Minute, u32)>,
}

impl Accumulator {
    fn add(&mut self, t: &Totals, r: &Rates, usages: &[Usage], own: (f64, u64)) {
        self.n += 1;
        let s = &mut self.total;
        s.cpu += t.cpu;
        s.cpu_max = s.cpu_max.max(t.cpu);
        s.mem += mb(t.mem_used);
        s.mem_max = s.mem_max.max(mb(t.mem_used));
        s.gpu += r.gpu;
        s.disk += r.disk;
        s.net += r.net;
        s.self_cpu += own.0;
        s.self_mem += mb(own.1);
        for u in usages {
            let (m, n) = self.items.entry(u.key.clone()).or_default();
            *n += 1;
            m.cpu += u.cpu;
            m.cpu_max = m.cpu_max.max(u.cpu);
            m.mem += mb(u.mem);
            m.mem_max = m.mem_max.max(mb(u.mem));
            m.io += u.io;
            m.net += u.net;
            m.gpu += u.gpu;
            m.vram += mb(u.vram);
            m.procs = m.procs.max(u.procs);
        }
    }

    fn finish(self) -> Option<(TotalMinute, Vec<(Key, Minute)>)> {
        if self.n == 0 {
            return None;
        }
        let n = self.n as f64;
        let mut s = self.total;
        for v in [&mut s.cpu, &mut s.mem, &mut s.gpu, &mut s.disk, &mut s.net, &mut s.self_cpu, &mut s.self_mem] {
            *v /= n;
        }
        // CPU와 I/O는 1분 전체로 나눠 합계가 맞게 하고, 메모리는 켜져 있던 동안의 평균으로 둔다.
        let items = self.items.into_iter().map(|(k, (mut m, seen))| {
            for v in [&mut m.cpu, &mut m.io, &mut m.net, &mut m.gpu] {
                *v /= n;
            }
            m.mem /= seen as f64;
            m.vram /= seen as f64;
            (k, m)
        });
        Some((s, items.collect()))
    }
}
