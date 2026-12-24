//! 화면에 보일 값을 모으는 스레드. 화면을 그리는 쪽은 여기서 넘긴 마지막 결과만 본다.

use std::collections::{HashMap, VecDeque};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui;
use moonlet::docker::{self, Inner};
use moonlet::drive::{self, Drive};
use moonlet::group::{self, Grouper, Key, Kind, Usage};
use moonlet::pdh::{Counters, Rates};
use moonlet::port;
use moonlet::record;
use moonlet::sample::{ProcId, Sampler, Totals};
use moonlet::store::{self, Baseline, Event, Live, More, Range, Store, mb};
use moonlet::usual::{self, Usual};

const TICK: Duration = Duration::from_secs(2);
/// 기록에서 읽는 값을 다시 읽는 간격.
const RELOAD: Duration = Duration::from_secs(10);
const RELEARN: Duration = Duration::from_secs(1800);
/// 수집기의 기록이 이보다 늦으면 멈춘 것으로 본다.
const STALE_SECS: i64 = 60;
pub const DAY: i64 = 86_400;

/// 화면이 지금 보고 싶은 것.
#[derive(Clone, PartialEq, Debug)]
pub struct Want {
    pub big: bool,
    /// 시간 그래프의 길이(초).
    pub span: i64,
    /// 지난 시각을 보고 있으면 그 시각.
    pub at: Option<i64>,
    pub open: Option<Key>,
    /// 이 시각까지의 자리 비움은 이미 확인했다.
    pub seen: i64,
}

#[derive(Clone, Debug)]
pub struct Child {
    pub id: ProcId,
    pub name: String,
    pub cpu: f64,
    pub mem: u64,
    pub gpu: f64,
    pub vram: u64,
    pub ports: Vec<u16>,
    pub priority: i32,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub usage: Usage,
    pub usual: Option<Baseline>,
    /// 지난 시각의 기록에는 없다.
    pub procs: Vec<Child>,
    /// 지난 시각에는 비어 있다.
    pub more: More,
}

#[derive(Clone, Default, Debug)]
pub struct Frame {
    pub totals: Totals,
    pub rates: Rates,
    pub rows: Vec<Row>,
}

/// 한 시각의 전체 CPU(%)와 메모리(%).
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub t: i64,
    pub cpu: f64,
    pub mem: f64,
}

#[derive(Clone, Debug)]
pub struct Away {
    pub end: i64,
    /// 비운 시간을 모두 더한 길이.
    pub secs: i64,
    pub events: Vec<Event>,
    /// 그동안 CPU를 많이 쓴 것과 평균 사용률.
    pub top: Vec<(Key, f64)>,
}

/// 기록 파일에서 읽은 것.
#[derive(Clone, Default, Debug)]
pub struct Past {
    /// 기록을 읽지 못한 까닭.
    pub error: Option<String>,
    /// 수집기가 돌고 있는가.
    pub recording: bool,
    pub docker: bool,
    pub hour: Vec<Point>,
    pub points: Vec<Point>,
    pub away: Vec<(i64, i64)>,
    pub events: Vec<Event>,
    /// 아직 확인하지 않은 자리 비움.
    pub unseen: Option<Away>,
    /// `Want::at`의 답. 기록이 없으면 안쪽이 `None`이다.
    pub at: Option<(i64, Option<Frame>)>,
    pub detail: Option<(Key, Vec<Point>)>,
    /// 전체 CPU(%)와 메모리(%)의 평소 범위.
    pub usual: Option<(Range, Range)>,
    /// 드라이브에 지금 남은 공간.
    pub drives: Vec<Drive>,
}

/// 열어 둔 컨테이너와 그 안의 프로세스. 읽지 못했으면 안쪽이 `None`이다.
pub type Inside = (Key, Option<Vec<Inner>>);

#[derive(Clone, Default)]
pub struct Data {
    /// 읽은 시각과 값. 오래됐으면 화면이 「멈춤」으로 보여 준다.
    pub now: Option<(Instant, i64, Arc<Frame>)>,
    pub past: Arc<Past>,
    pub inside: Option<Arc<Inside>>,
}

pub struct Feed {
    pub shared: Arc<Mutex<Data>>,
    ask: Sender<Want>,
}

impl Feed {
    pub fn start(ctx: egui::Context, want: Want) -> Result<Self> {
        let shared = Arc::<Mutex<Data>>::default();
        let (ask, asked) = channel();
        // 도커가 답하지 않아도 숫자가 멈추지 않게 따로 읽는다.
        let (look, looked) = channel::<(Key, Vec<String>)>();
        let (c, out) = (ctx.clone(), shared.clone());
        std::thread::Builder::new().name("inside".into()).spawn(move || {
            while let Ok(first) = looked.recv() {
                let (key, ids) = looked.try_iter().last().unwrap_or(first);
                let found = docker::inside(&ids).ok();
                if let Ok(mut d) = out.lock() {
                    d.inside = Some(Arc::new((key, found)));
                }
                c.request_repaint();
            }
        })?;
        let out = shared.clone();
        std::thread::Builder::new().name("feed".into()).spawn(move || run(&ctx, &out, &asked, want, &look))?;
        Ok(Self { shared, ask })
    }

    pub fn want(&self, w: &Want) {
        let _ = self.ask.send(w.clone());
    }

    pub fn data(&self) -> Data {
        self.shared.lock().map(|d| d.clone()).unwrap_or_default()
    }
}

fn run(
    ctx: &egui::Context, out: &Mutex<Data>, asked: &Receiver<Want>, mut want: Want, look: &Sender<(Key, Vec<String>)>,
) {
    let mut now = Now::default();
    let mut book = Book::default();
    let mut next = Instant::now();
    let mut reload = Instant::now();
    loop {
        let mut tick = false;
        match asked.recv_timeout(next.saturating_duration_since(Instant::now())) {
            Ok(w) => {
                // 시간 그래프를 끄는 동안에는 여러 번 온다. 마지막 것만 답한다.
                want = asked.try_iter().last().unwrap_or(w);
                reload = Instant::now();
            }
            Err(RecvTimeoutError::Timeout) => {
                next = Instant::now() + TICK;
                tick = true;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
        let mut fresh = None;
        if Instant::now() >= reload {
            reload = Instant::now() + RELOAD;
            fresh = Some(book.read(&want).unwrap_or_else(|e| {
                // 파일이 바뀌었을 수 있으므로 다음에는 새로 연다.
                book.store = None;
                Past { error: Some(format!("{e:#}")), ..Past::default() }
            }));
            let open = want.open.as_ref().filter(|k| want.big && want.at.is_none() && k.kind == Kind::Docker);
            if let Some((key, m)) = open.and_then(|k| Some((k, book.more.get(k)?))) {
                let _ = look.send((key.clone(), m.containers.clone()));
            }
        }
        if tick {
            now.read(&book);
        }
        if let Ok(mut d) = out.lock() {
            if let Some(p) = fresh {
                d.past = Arc::new(p);
            }
            d.now = now.last.clone();
        }
        ctx.request_repaint();
    }
}

/// 지금 값. 수집기가 꺼져 있어도 볼 수 있게 직접 읽는다.
#[derive(Default)]
struct Now {
    sampler: Sampler,
    grouper: Grouper,
    counters: Option<Counters>,
    rates: Rates,
    ports: HashMap<u32, Vec<u16>>,
    ticks: u32,
    last: Option<(Instant, i64, Arc<Frame>)>,
}

impl Now {
    fn read(&mut self, book: &Book) {
        match self.counters.as_mut().map(Counters::read) {
            Some(Ok(Some(r))) => self.rates = r,
            Some(Ok(None)) => {}
            _ => {
                self.counters = Counters::open().ok();
                if let Some(c) = &mut self.counters {
                    let _ = c.read();
                }
            }
        }
        // 실패하면 앞의 값이 남고, 시각이 오래돼 화면에 「멈춤」으로 보인다.
        let Ok(Some(sample)) = self.sampler.sample() else {
            return;
        };
        let Ok(keys) = self.grouper.keys(&sample.procs) else {
            return;
        };
        // 포트는 자주 바뀌지 않는다.
        if self.ticks.is_multiple_of(3) {
            self.ports = port::listening().unwrap_or_default();
        }
        self.ticks = self.ticks.wrapping_add(1);
        let mut more = group::more(&sample.procs, &keys, &self.ports);
        for (key, known) in &book.more {
            if key.kind == Kind::Docker {
                more.insert(key.clone(), known.clone());
            } else if let Some(m) = more.get_mut(key) {
                m.quiet = known.quiet;
            }
        }
        let mut usages = group::sum(&sample.procs, &keys, &self.rates.gpus);
        record::merge(&mut usages, &book.containers);
        let mut procs: HashMap<&Key, Vec<Child>> = HashMap::new();
        for (p, k) in sample.procs.iter().zip(&keys) {
            let (gpu, vram) = self.rates.gpus.of(std::iter::once(p.id.pid));
            let child = Child {
                id: p.id,
                name: p.name.clone(),
                cpu: p.cpu,
                mem: p.mem,
                gpu,
                vram,
                ports: self.ports.get(&p.id.pid).cloned().unwrap_or_default(),
                priority: p.priority,
            };
            procs.entry(k).or_default().push(child);
        }
        let rows = usages.into_iter().map(|u| Row {
            usual: book.usual.of(&u.key),
            procs: procs.remove(&u.key).unwrap_or_default(),
            more: more.remove(&u.key).unwrap_or_default(),
            usage: u,
        });
        let frame = Frame { rows: rows.collect(), totals: sample.totals.clone(), rates: self.rates.clone() };
        self.last = Some((Instant::now(), store::now(), Arc::new(frame)));
    }
}

#[derive(Default)]
struct Book {
    store: Option<Store>,
    learned: Option<Instant>,
    usual: Usual,
    total: Option<(Range, Range)>,
    containers: Vec<Usage>,
    more: HashMap<Key, More>,
}

impl Book {
    fn read(&mut self, want: &Want) -> Result<Past> {
        if self.store.is_none() {
            self.store = Some(Store::read_only()?);
        }
        let Some(store) = &self.store else {
            return Ok(Past::default());
        };
        let t = store::now();
        if self.learned.is_none_or(|l| l.elapsed() > RELEARN) {
            self.usual = Usual::learn(store)?;
            self.total = total_usual(store, t)?;
            self.learned = Some(Instant::now());
        }
        let live = store.live()?.unwrap_or_default();
        let recording = t - live.t <= STALE_SECS;
        self.containers = if recording { containers(&live) } else { Vec::new() };

        self.more = if recording {
            live.items.iter().map(|i| (i.usage.key.clone(), i.more.clone())).collect()
        } else {
            HashMap::new()
        };

        let mut out = Past { recording, docker: live.docker, usual: self.total, ..Past::default() };
        out.hour = points(store, t - 3600, 60)?;
        let since = t - DAY;
        out.unseen = unseen(store, t, want.seen)?;
        if !want.big {
            // 접힌 창에는 지금 계속되는 일만 보인다.
            out.events = store.events(t, t)?.into_iter().filter(|e| e.end.is_none()).collect();
            return Ok(out);
        }
        out.drives = drive::drives();
        out.events = store.events(since, t)?;
        let from = t - want.span;
        out.points = points(store, from, step(want.span))?;
        out.away = store.away(from)?.into_iter().map(|(a, b)| (a, b.unwrap_or(t))).collect();
        if let Some(at) = want.at {
            out.at = Some((at, self.frame(store, at)?));
        }
        if let Some(key) = &want.open {
            out.detail = Some((key.clone(), detail(store, key, from, step(want.span))?));
        }
        Ok(out)
    }

    fn frame(&self, store: &Store, at: i64) -> Result<Option<Frame>> {
        let t: Option<i64> =
            store.db.query_row("SELECT MAX(t) FROM total WHERE t <= ?1 AND t > ?1 - 120", [at], |r| r.get(0))?;
        let Some(t) = t else { return Ok(None) };
        let mem_total = store.live()?.map_or(0, |l| l.mem_total);
        let mut out = store.db.query_row("SELECT cpu, mem, gpu, disk, net FROM total WHERE t = ?", [t], |r| {
            Ok(Frame {
                totals: Totals { cpu: r.get(0)?, mem_used: bytes(r.get(1)?), mem_total, ..Totals::default() },
                rates: Rates { gpu: r.get(2)?, disk: r.get(3)?, net: r.get(4)?, ..Rates::default() },
                rows: Vec::new(),
            })
        })?;
        let mut q = store.db.prepare_cached(
            "SELECT kind, place, name, cpu, mem, io, net, procs, gpu, vram FROM usage JOIN item ON id = item WHERE t = ?",
        )?;
        let rows = q.query_map([t], |r| {
            Ok(Usage {
                key: Key { kind: Kind::parse(&r.get::<_, String>(0)?), place: r.get(1)?, name: r.get(2)? },
                cpu: r.get(3)?,
                mem: bytes(r.get(4)?),
                io: r.get(5)?,
                net: r.get(6)?,
                procs: r.get(7)?,
                gpu: r.get(8)?,
                vram: bytes(r.get(9)?),
            })
        })?;
        for usage in rows {
            let usage = usage?;
            out.rows.push(Row { usual: self.usual.of(&usage.key), usage, procs: Vec::new(), more: More::default() });
        }
        Ok(Some(out))
    }
}

fn containers(live: &Live) -> Vec<Usage> {
    let all = live.items.iter().filter(|i| i.usage.key.kind == Kind::Docker);
    all.map(|i| i.usage.clone()).collect()
}

/// 그래프의 점이 360개쯤 되게 묶는다.
fn step(span: i64) -> i64 {
    (span / 360 / 60).max(1) * 60
}

fn points(store: &Store, since: i64, step: i64) -> Result<Vec<Point>> {
    let total = store.live()?.map_or(0.0, |l| mb(l.mem_total)).max(1.0);
    let mut q = store
        .db
        .prepare_cached("SELECT t / ?1 * ?1, AVG(cpu), AVG(mem) FROM total WHERE t >= ?2 GROUP BY 1 ORDER BY 1")?;
    let rows = q.query_map([step, since], |r| {
        Ok(Point { t: r.get(0)?, cpu: r.get(1)?, mem: r.get::<_, f64>(2)? / total * 100.0 })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 여기서는 메모리가 MB다.
fn detail(store: &Store, key: &Key, since: i64, step: i64) -> Result<Vec<Point>> {
    let mut q = store.db.prepare_cached(
        "SELECT t / ?1 * ?1, AVG(cpu), AVG(mem) FROM usage JOIN item ON id = item
         WHERE t >= ?2 AND kind = ?3 AND place = ?4 AND name = ?5 GROUP BY 1 ORDER BY 1",
    )?;
    let rows = q.query_map((step, since, key.kind.as_str(), &key.place, &key.name), |r| {
        Ok(Point { t: r.get(0)?, cpu: r.get(1)?, mem: r.get(2)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 아직 확인하지 않은 자리 비움을 모두 합친다. 잠깐 들여다보고 다시 나가도 앞의 일이 사라지지 않게 한다.
fn unseen(store: &Store, t: i64, seen: i64) -> Result<Option<Away>> {
    let since = seen.max(t - DAY);
    let all: Vec<(i64, i64)> =
        store.away(since)?.into_iter().filter_map(|(a, b)| Some((a, b?))).filter(|(_, b)| *b > since).collect();
    let (Some((start, _)), Some((_, end))) = (all.first(), all.last()) else {
        return Ok(None);
    };
    let mut events = store.events(*start, *end)?;
    events.retain(|e| all.iter().any(|(a, b)| e.start < *b && e.end.is_none_or(|end| end > *a)));
    let mut q = store.db.prepare_cached(
        "WITH gone AS (SELECT t FROM total JOIN away ON t >= start AND t < \"end\" WHERE \"end\" > ?1)
         SELECT place, name, kind, SUM(cpu) / (SELECT COUNT(*) FROM gone) FROM usage JOIN item ON id = item
         WHERE t IN gone AND kind <> 'system' GROUP BY item ORDER BY 4 DESC LIMIT 3",
    )?;
    let top = q.query_map([since], |r| {
        Ok((Key { place: r.get(0)?, name: r.get(1)?, kind: Kind::parse(&r.get::<_, String>(2)?) }, r.get(3)?))
    })?;
    let top = top.collect::<Result<Vec<_>, _>>()?;
    Ok(Some(Away { end: *end, secs: all.iter().map(|(a, b)| b - a).sum(), events, top }))
}

fn total_usual(store: &Store, t: i64) -> Result<Option<(Range, Range)>> {
    let all = points(store, t - 7 * DAY, 60)?;
    if all.len() < usual::ENOUGH_MINUTES {
        return Ok(None);
    }
    let range = |f: fn(&Point) -> f64| usual::range(&mut all.iter().map(|p| f(p) as f32).collect::<Vec<_>>());
    Ok(Some((range(|p| p.cpu), range(|p| p.mem))))
}

fn bytes(mb: f64) -> u64 {
    (mb * 1_048_576.0) as u64
}

/// 최근 값을 담은 한 시간짜리 그래프. 1분 기록의 끝에 지금 값을 붙인다.
pub fn hour(data: &Data) -> VecDeque<Point> {
    let mut out: VecDeque<Point> = data.past.hour.iter().copied().collect();
    if let Some((_, t, f)) = &data.now {
        out.push_back(Point { t: *t, cpu: f.totals.cpu, mem: mem_pct(&f.totals) });
    }
    out
}

pub fn mem_pct(t: &Totals) -> f64 {
    t.mem_used as f64 / t.mem_total.max(1) as f64 * 100.0
}

/// 기록이 빈 구간. 첫 기록보다 앞은 Moonlet을 쓰기 전일 수 있어 세지 않는다.
pub fn gap_after(points: &[Point], now: i64) -> Vec<(i64, i64)> {
    let gap = crate::theme::gap(points);
    let mut out: Vec<(i64, i64)> =
        points.windows(2).filter(|w| w[1].t - w[0].t > gap).map(|w| (w[0].t, w[1].t)).collect();
    out.extend(points.last().filter(|p| now - p.t > gap + 60).map(|p| (p.t, now)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 확인하지_않은_자리_비움을_모두_합친다() {
        let store = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        let t = store::now();
        let sql = format!(
            "INSERT INTO away VALUES({}, {}), ({}, {}), ({}, NULL);
             INSERT INTO event(what, start, \"end\", peak, first) VALUES('pc_cpu', {}, {}, 90, 90), ('pc_cpu', {}, {}, 90, 90);",
            t - 9000, t - 6000, t - 4000, t - 3000, t - 700,
            t - 8000, t - 7000, t - 5500, t - 5000,
        );
        store.db.execute_batch(&sql).unwrap();
        let a = unseen(&store, t, 0).unwrap().unwrap();
        // 자리에 있던 동안의 일은 빠지고, 아직 돌아오지 않은 것은 세지 않는다.
        assert_eq!((a.end, a.secs, a.events.len()), (t - 3000, 4000, 1));
        assert_eq!(unseen(&store, t, t - 6000).unwrap().unwrap().secs, 1000);
        assert!(unseen(&store, t, t - 3000).unwrap().is_none());
    }
}
