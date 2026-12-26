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

use crate::unit::Unit;

const TICK: Duration = Duration::from_secs(2);
/// 기록에서 읽는 값을 다시 읽는 간격.
const RELOAD: Duration = Duration::from_secs(10);
const RELEARN: Duration = Duration::from_secs(1800);
/// 하루 평균처럼 천천히 바뀌고 읽을 것이 많은 값.
const REMEAN: Duration = Duration::from_secs(60);
/// 자세히 볼 때 그리는 그래프의 길이(초).
pub const DETAIL: i64 = 6 * 3600;
/// 수집기의 기록이 이보다 늦으면 멈춘 것으로 본다.
const STALE_SECS: i64 = 60;
pub const DAY: i64 = 86_400;

/// 화면이 지금 보고 싶은 것.
#[derive(Clone, PartialEq, Debug)]
pub struct Want {
    pub big: bool,
    /// 「지난 일」을 보고 있으면 그 기간.
    pub past: Option<Period>,
    /// 그 안에서 고른 시각.
    pub at: Option<i64>,
    pub open: Option<Open>,
    /// 이 시각까지의 자리 비움은 이미 확인했다.
    pub seen: i64,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Period {
    /// 지금까지의 길이(초).
    Last(i64),
    /// 자리를 비운 동안.
    Away(i64, i64),
}

impl Period {
    fn range(self, now: i64) -> (i64, i64) {
        match self {
            Period::Last(secs) => (now - secs, now),
            Period::Away(a, b) => (a, b),
        }
    }

    /// 그래프의 한 점이 덮는 길이. 점이 90개쯤 되게 한다.
    pub fn step(self) -> i64 {
        let (a, b) = self.range(0);
        ((b - a) / 90 / 60).max(1) * 60
    }
}

/// 옆에 자세히 열어 둔 것.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Open {
    Unit(Unit),
    Item(Key),
    /// 묶음 가운데 한 프로그램의 것만. 프로그램별로 볼 때 쓴다. 이렇게 나눈 지난 기록은 없다.
    Part(Unit, Key),
}

impl Open {
    pub fn has(&self, key: &Key) -> bool {
        match self {
            Open::Unit(u) => u.has(key),
            Open::Item(k) => k == key,
            Open::Part(..) => false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Child {
    pub id: ProcId,
    pub name: String,
    pub cpu: f64,
    pub mem: u64,
    pub io: f64,
    pub gpu: f64,
    pub vram: u64,
    pub ports: Vec<u16>,
    pub priority: i32,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub usage: Usage,
    pub usual: Option<Baseline>,
    pub procs: Vec<Child>,
    pub more: More,
}

#[derive(Clone, Default, Debug)]
pub struct Frame {
    pub totals: Totals,
    pub rates: Rates,
    pub rows: Vec<Row>,
}

impl Frame {
    /// 어느 프로세스의 것도 아닌 메모리.
    pub fn outside(&self) -> u64 {
        self.totals.mem_used.saturating_sub(self.rows.iter().map(|r| r.usage.mem).sum())
    }

    /// `outside`를 아는 만큼 나눈 것. 더하면 `outside`와 같다.
    pub fn outside_parts(&self) -> [(&'static str, u64); 3] {
        let all = self.outside();
        let kernel = self.rates.kernel.min(all);
        let cache = self.rates.cache.min(all - kernel);
        [("커널과 드라이버", kernel), ("파일 캐시", cache), ("함께 쓰는 메모리, 가상 머신 등", all - kernel - cache)]
    }
}

/// 한 시각의 전체 CPU(%)와 메모리(%).
#[derive(Clone, Copy, Debug)]
pub struct Point {
    pub t: i64,
    pub cpu: f64,
    pub mem: f64,
}

/// 아직 확인하지 않은 자리 비움. 여러 번이면 처음부터 끝까지다.
#[derive(Clone, Copy, Debug)]
pub struct Away {
    pub start: i64,
    pub end: i64,
    /// 그동안 평소와 달랐던 일의 수.
    pub count: usize,
}

/// 묶음마다의 평균 CPU(%)와 메모리(MB).
pub type Mean = Vec<(Key, f64, f64)>;

/// 「지난 일」이 보여 주는 기간의 기록.
#[derive(Clone, Debug)]
pub struct Chart {
    pub period: Period,
    pub from: i64,
    pub to: i64,
    pub points: Vec<Point>,
    pub away: Vec<(i64, i64)>,
    pub events: Vec<Event>,
    pub mean: Arc<Mean>,
}

/// 평소의 CPU와 메모리.
type Normal = (Range, Range);

/// 열어 둔 것의 지난 기록. 여기서는 메모리가 MB다.
#[derive(Clone, Default, Debug)]
pub struct Detail {
    pub points: Vec<Point>,
    /// 여러 묶음을 더한 값의 평소 범위. 묶음 하나를 열었으면 `Row::usual`을 쓴다.
    pub usual: Option<Normal>,
    /// 지난 하루 동안 평소와 달랐던 일. 계속되는 것과 최근 것이 앞에 온다.
    pub events: Vec<Event>,
}

/// 기록 파일에서 읽은 것.
#[derive(Clone, Default, Debug)]
pub struct Past {
    /// 기록을 읽지 못한 까닭.
    pub error: Option<String>,
    /// 수집기가 돌고 있는가.
    pub recording: bool,
    pub hour: Vec<Point>,
    /// 지금 계속되는, 평소와 다른 일.
    pub events: Vec<Event>,
    pub unseen: Option<Away>,
    /// 하루 안에 마지막으로 자리를 비운 시간.
    pub last_away: Option<(i64, i64)>,
    pub chart: Option<Arc<Chart>>,
    /// `Want::at`의 답.
    pub at: Option<(i64, Mean)>,
    pub detail: Option<(Open, Detail)>,
    /// 평소를 비교할 만큼 기록이 쌓였는가.
    pub learned: bool,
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
            let open = match &want.open {
                Some(Open::Item(k)) if want.big && k.kind == Kind::Docker => Some(k),
                _ => None,
            };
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
                io: p.io,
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
    learned_enough: bool,
    containers: Vec<Usage>,
    more: HashMap<Key, More>,
    mean: Option<(Period, Instant, Arc<Mean>)>,
    /// 열어 둔 것의 평소 범위.
    opened: Option<(Open, Instant, Option<Normal>)>,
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
            let minutes: isize =
                store.db.query_row("SELECT COUNT(*) FROM total WHERE t > ?", [t - 7 * DAY], |r| r.get(0))?;
            self.learned_enough = minutes >= usual::ENOUGH_MINUTES as isize;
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

        let mut out = Past { recording, learned: self.learned_enough, ..Past::default() };
        out.hour = points(store, (t - 3600, t), 60)?;
        out.unseen = unseen(store, t, want.seen)?;
        out.events = store.events(t, t)?.into_iter().filter(|e| e.end.is_none()).collect();
        if !want.big {
            return Ok(out);
        }
        out.drives = drive::drives();
        out.last_away = store.away(t - DAY)?.into_iter().filter_map(|(a, b)| Some((a, b?))).next_back();
        if let Some(period) = want.past {
            let (from, to) = period.range(t);
            let old = self.mean.take().filter(|(p, at, _)| *p == period && at.elapsed() < REMEAN);
            let (_, at, mean) = match old {
                Some(m) => m,
                None => (period, Instant::now(), Arc::new(mean(store, from, to)?)),
            };
            self.mean = Some((period, at, mean.clone()));
            out.chart = Some(Arc::new(Chart {
                period,
                from,
                to,
                points: points(store, (from, to), period.step())?,
                away: store.away(from)?.into_iter().map(|(a, b)| (a, b.unwrap_or(t))).filter(|a| a.0 < to).collect(),
                events: store.events(from, to)?,
                mean,
            }));
            if let Some(at) = want.at {
                let start = at / period.step() * period.step();
                out.at = Some((at, self::mean(store, start, start + period.step())?));
            }
        }
        if let Some(open) = &want.open {
            let ids = ids(store, open)?;
            let old = self.opened.take().filter(|(o, at, _)| o == open && at.elapsed() < RELEARN);
            let (_, at, usual) = match old {
                Some(o) => o,
                None if !matches!(open, Open::Unit(_)) => (open.clone(), Instant::now(), None),
                None => (open.clone(), Instant::now(), together(store, open, &ids, t)?),
            };
            self.opened = Some((open.clone(), at, usual));
            let mut events = store.events(t - DAY, t)?;
            events.retain(|e| e.item.as_ref().is_some_and(|k| open.has(k)));
            out.detail = Some((open.clone(), Detail { points: sums(store, &ids, t - DETAIL, 240)?, usual, events }));
        }
        Ok(out)
    }
}

fn containers(live: &Live) -> Vec<Usage> {
    let all = live.items.iter().filter(|i| i.usage.key.kind == Kind::Docker);
    all.map(|i| i.usage.clone()).collect()
}

fn points(store: &Store, (from, to): (i64, i64), step: i64) -> Result<Vec<Point>> {
    let total = store.live()?.map_or(0.0, |l| mb(l.mem_total)).max(1.0);
    let mut q = store.db.prepare_cached(
        "SELECT t / ?1 * ?1, AVG(cpu), AVG(mem) FROM total WHERE t >= ?2 AND t <= ?3 GROUP BY 1 ORDER BY 1",
    )?;
    let rows = q.query_map([step, from, to], |r| {
        Ok(Point { t: r.get(0)?, cpu: r.get(1)?, mem: r.get::<_, f64>(2)? / total * 100.0 })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 그동안 한 번이라도 돈 것의 평균. 꺼져 있던 시간은 0으로 센다.
fn mean(store: &Store, from: i64, to: i64) -> Result<Mean> {
    let mut q = store.db.prepare_cached(
        "SELECT kind, place, name, cpu, mem FROM (
           SELECT item, SUM(cpu) / n AS cpu, SUM(mem) / n AS mem
           FROM usage, (SELECT MAX(COUNT(*), 1) AS n FROM total WHERE t >= ?1 AND t < ?2)
           WHERE t >= ?1 AND t < ?2 GROUP BY item) JOIN item ON id = item",
    )?;
    let rows = q.query_map([from, to], |r| {
        let key = Key { kind: Kind::parse(&r.get::<_, String>(0)?), place: r.get(1)?, name: r.get(2)? };
        Ok((key, r.get(3)?, r.get(4)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 열어 둔 것에 든 묶음의 번호. SQL에 그대로 넣을 수 있게 쉼표로 잇는다.
fn ids(store: &Store, open: &Open) -> Result<String> {
    let mut q = store.db.prepare_cached("SELECT id, kind, place, name FROM item")?;
    let mut rows = q.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let key = Key { kind: Kind::parse(&r.get::<_, String>(1)?), place: r.get(2)?, name: r.get(3)? };
        if open.has(&key) {
            out.push(r.get::<_, i64>(0)?.to_string());
        }
    }
    Ok(out.join(","))
}

/// 여러 묶음을 1분마다 더한 뒤 `step`초씩 평균한 것.
fn sums(store: &Store, ids: &str, since: i64, step: i64) -> Result<Vec<Point>> {
    let mut q = store.db.prepare(&format!(
        "SELECT t / ?1 * ?1, AVG(cpu), AVG(mem) FROM
           (SELECT t, SUM(cpu) AS cpu, SUM(mem) AS mem FROM usage WHERE item IN ({ids}) AND t >= ?2 GROUP BY t)
         GROUP BY 1 ORDER BY 1"
    ))?;
    let rows = q.query_map([step, since], |r| Ok(Point { t: r.get(0)?, cpu: r.get(1)?, mem: r.get(2)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// 여러 묶음을 더한 값의 평소 범위. 평소와 달랐던 시간은 뺀다.
fn together(store: &Store, open: &Open, ids: &str, t: i64) -> Result<Option<Normal>> {
    let mut all = sums(store, ids, t - 7 * DAY, 60)?;
    let events = store.events(t - 3 * DAY, t)?;
    let odd: Vec<_> = events.iter().filter(|e| e.item.as_ref().is_some_and(|k| open.has(k))).collect();
    all.retain(|p| !odd.iter().any(|e| p.t >= e.start - 120 && e.end.is_none_or(|end| p.t <= end)));
    if all.len() < usual::ENOUGH_MINUTES {
        return Ok(None);
    }
    let range = |f: fn(&Point) -> f64| usual::range(&mut all.iter().map(|p| f(p) as f32).collect::<Vec<_>>());
    Ok(Some((range(|p| p.cpu), range(|p| p.mem))))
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
    Ok(Some(Away { start: *start, end: *end, count: events.len() }))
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
        assert_eq!((a.start, a.end, a.count), (t - 9000, t - 3000, 1));
        assert_eq!(unseen(&store, t, t - 6000).unwrap().unwrap().start, t - 4000);
        assert!(unseen(&store, t, t - 3000).unwrap().is_none());
    }
}
