//! 기록을 사람과 에이전트가 읽을 문장으로 답한다. 명령줄과 MCP가 함께 쓴다.

use std::fmt::Write;

use anyhow::{Context, Result, bail};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime, civil};
use rusqlite::params;

use crate::bank;
use crate::group::{Key, Kind};
use crate::store::{self, Baseline, Event, Live, LiveItem, Store, What, mb};
use crate::usual::Usual;

/// 기록이 이보다 늦으면 지금 값이라고 하지 않는다.
const STALE_SECS: i64 = 60;
/// 초당 이만큼 읽고 쓰면 함께 알려 준다.
pub const BUSY_IO: f64 = 5.0 * 1_048_576.0;

pub fn now() -> Result<String> {
    let store = Store::read_only()?;
    let live = store.live()?.context("아직 기록이 없습니다")?;
    let t = store::now();
    let mut out = String::new();
    if let Some(w) = stale(&live, t) {
        writeln!(out, "{w}")?;
    }
    let used = mb(live.mem_used) / 1024.0;
    let total = mb(live.mem_total) / 1024.0;
    writeln!(out, "{} 기준(최근 10초 평균)", clock(live.t))?;
    writeln!(
        out,
        "CPU {:.0}%, 메모리 {used:.1}/{total:.1}GB({:.0}%), GPU {:.0}%, 디스크 {}{:.0}%, 네트워크 {}/s",
        live.cpu,
        used / total * 100.0,
        live.gpu,
        if live.disk_name.is_empty() { String::new() } else { format!("{} ", live.disk_name) },
        live.disk,
        size(live.net)
    )?;
    writeln!(out, "남은 여유: CPU {:.0}%, 메모리 {:.1}GB", 100.0 - live.cpu, total - used)?;
    if !live.docker {
        writeln!(out, "도커는 꺼져 있거나 응답하지 않습니다.")?;
    }

    let open: Vec<Event> = store.events(t - 60, t)?.into_iter().filter(|e| e.end.is_none()).collect();
    writeln!(out, "\n지금 평소와 다른 것")?;
    if open.is_empty() {
        writeln!(out, "- 없음")?;
    }
    for e in &open {
        writeln!(out, "- {}", describe(e))?;
    }

    let list = |out: &mut String, title: &str, mut items: Vec<&LiveItem>, by: fn(&LiveItem) -> f64| -> Result<()> {
        items.sort_by(|a, b| by(b).total_cmp(&by(a)));
        writeln!(out, "\n{title}")?;
        for i in items.iter().take(8).filter(|i| by(i) > 0.05) {
            writeln!(out, "- {}", item(i))?;
        }
        Ok(())
    };
    list(&mut out, "CPU를 많이 쓰는 것", live.items.iter().collect(), |i| i.usage.cpu)?;
    list(&mut out, "메모리를 많이 쓰는 것", live.items.iter().collect(), |i| mb(i.usage.mem))?;
    // 디스크 외의 I/O도 섞인 값이라 조금 읽고 쓴 것은 뺀다.
    let reading: Vec<&LiveItem> = live.items.iter().filter(|i| i.usage.io >= BUSY_IO).collect();
    if !reading.is_empty() {
        list(&mut out, "많이 읽고 쓰는 것", reading, |i| i.usage.io)?;
    }
    let dev: Vec<&LiveItem> =
        live.items.iter().filter(|i| matches!(i.usage.key.kind, Kind::Dev | Kind::Docker)).collect();
    if !dev.is_empty() {
        writeln!(out, "\n실행 중인 개발 작업과 컨테이너")?;
        for i in dev {
            writeln!(out, "- {}", item(i))?;
        }
    }
    let bank: Vec<&LiveItem> = live.items.iter().filter(|i| i.usage.key.place == bank::PLACE).collect();
    if !bank.is_empty() {
        writeln!(out, "\n켜져 있는 은행 보안 프로그램")?;
        for i in bank {
            writeln!(out, "- {}", item(i))?;
        }
    }
    let left = live.cpu - live.items.iter().map(|i| i.usage.cpu).sum::<f64>();
    if left >= 1.0 {
        writeln!(out, "\n어느 프로그램의 것인지 나누지 못한 CPU(금방 켜졌다 꺼진 프로그램 등): {}", pct(left))?;
    }
    let known: f64 = live.items.iter().map(|i| mb(i.usage.mem)).sum::<f64>() / 1024.0;
    writeln!(out, "\n프로세스에 속하지 않는 메모리(커널, 공유, 드라이버): {:.1}GB", (used - known).max(0.0))?;
    Ok(out)
}

pub fn events(hours: f64) -> Result<String> {
    let store = Store::read_only()?;
    let until = store::now();
    let since = until - (hours.clamp(0.1, 24.0 * 90.0) * 3600.0) as i64;
    let mut out = String::new();
    if let Some(w) = store.live()?.and_then(|l| stale(&l, until)) {
        writeln!(out, "{w}")?;
    }
    writeln!(out, "{}부터 지금까지 평소와 달랐던 일", clock(since))?;
    let events = store.events(since, until)?;
    if events.is_empty() {
        writeln!(out, "- 없음")?;
    }
    for e in events.iter().take(60) {
        writeln!(out, "- {}", describe(e))?;
    }
    if events.len() > 60 {
        writeln!(out, "- 그 밖에 {}건", events.len() - 60)?;
    }
    let (cpu, cpu_t, mem, mem_t): (Option<f64>, Option<i64>, Option<f64>, Option<i64>) = store.db.query_row(
        "SELECT (SELECT MAX(cpu) FROM total WHERE t >= ?1), (SELECT t FROM total WHERE t >= ?1 ORDER BY cpu DESC LIMIT 1),
                (SELECT MAX(mem) FROM total WHERE t >= ?1), (SELECT t FROM total WHERE t >= ?1 ORDER BY mem DESC LIMIT 1)",
        [since],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if let (Some(cpu), Some(ct), Some(mem), Some(mt)) = (cpu, cpu_t, mem, mem_t) {
        writeln!(out, "\n가장 바빴던 1분: CPU {cpu:.0}%({}), 메모리 {:.1}GB({})", clock(ct), mem / 1024.0, clock(mt))?;
    }
    for (a, b) in store.away(since)? {
        match b {
            Some(b) => writeln!(out, "사람이 자리를 비운 시간: {}~{}", clock(a), clock(b))?,
            None => writeln!(out, "사람이 {}부터 자리를 비우고 있습니다", clock(a))?,
        }
    }
    for (a, b) in gaps(&store, since, until)? {
        writeln!(out, "기록 없음: {}~{}(절전이었거나 Moonlet이 꺼져 있었습니다)", clock(a), clock(b))?;
    }
    Ok(out)
}

pub fn at(when: &str, minutes: i64) -> Result<String> {
    let store = Store::read_only()?;
    let t = parse_time(when)?;
    let half = minutes.clamp(1, 240) * 30;
    let (a, b) = ((t - half) / 60 * 60, t + half);
    let row = store.db.query_row(
        "SELECT AVG(cpu), MAX(cpu_max), AVG(mem), AVG(gpu), AVG(disk), AVG(net), COUNT(*) FROM total WHERE t >= ? AND t < ?",
        [a, b],
        |r| {
            Ok((
                r.get::<_, Option<f64>>(0)?,
                r.get::<_, Option<f64>>(1)?,
                r.get::<_, Option<f64>>(2)?,
                r.get::<_, Option<f64>>(3)?,
                r.get::<_, Option<f64>>(4)?,
                r.get::<_, Option<f64>>(5)?,
                r.get::<_, i64>(6)?,
            ))
        },
    )?;
    let (Some(cpu), Some(max), Some(mem), Some(gpu), Some(disk), Some(net), n) = row else {
        return Ok(format!("{}~{}에는 기록이 없습니다. 절전이었거나 Moonlet이 꺼져 있었습니다.", clock(a), clock(b)));
    };
    let mut out = String::new();
    writeln!(out, "{}~{}(기록된 {n}분 평균)", clock(a), clock(b))?;
    writeln!(
        out,
        "CPU {cpu:.0}%(최고 {max:.0}%), 메모리 {:.1}GB, GPU {gpu:.0}%, 디스크 {disk:.0}%, 네트워크 {}/s",
        mem / 1024.0,
        size(net)
    )?;
    for (title, order) in [("CPU를 많이 쓴 것", "2"), ("메모리를 많이 쓴 것", "4"), ("많이 읽고 쓴 것", "5")]
    {
        writeln!(out, "\n{title}")?;
        let sql = format!(
            "SELECT item, SUM(cpu) / ?3, MAX(cpu_max), AVG(mem), SUM(io) / ?3, SUM(net) / ?3
             FROM usage WHERE t >= ?1 AND t < ?2 GROUP BY item ORDER BY {order} DESC LIMIT 10"
        );
        list_usage(&store, &mut out, &sql, a, b, n)?;
    }
    writeln!(out, "\n컨테이너")?;
    let sql = "SELECT item, SUM(cpu) / ?3, MAX(cpu_max), AVG(mem), SUM(io) / ?3, SUM(net) / ?3
               FROM usage JOIN item ON id = item WHERE kind = 'docker' AND t >= ?1 AND t < ?2
               GROUP BY item ORDER BY 6 DESC LIMIT 20";
    if list_usage(&store, &mut out, sql, a, b, n)? == 0 {
        writeln!(out, "- 기록 없음")?;
    }
    writeln!(out, "\n그때 평소와 달랐던 일")?;
    let events = store.events(a, b)?;
    if events.is_empty() {
        writeln!(out, "- 없음")?;
    }
    for e in events {
        writeln!(out, "- {}", describe(&e))?;
    }
    Ok(out)
}

pub fn task(name: &str) -> Result<String> {
    let store = Store::read_only()?;
    let found = find(&store, name)?;
    let usual = Usual::learn(&store)?;
    let live = store.live()?;
    let fresh = live.as_ref().is_some_and(|l| stale(l, store::now()).is_none());
    let mut out = String::new();
    for (id, key) in found.iter().take(12) {
        writeln!(out, "{}", key.title())?;
        match usual.of(key) {
            Some(b) => writeln!(out, "- 평소: {}", range(&b))?,
            None => writeln!(out, "- 평소: 기록이 한 시간이 안 돼 아직 모릅니다")?,
        }
        let now = live.as_ref().filter(|_| fresh).and_then(|l| l.items.iter().find(|i| i.usage.key == *key));
        match now {
            Some(i) => writeln!(out, "- 지금: CPU {:.1}%, 메모리 {}", i.usage.cpu, gb(mb(i.usage.mem)))?,
            None if fresh => writeln!(out, "- 지금은 실행 중이 아닙니다")?,
            None => {}
        }
        // 켜 두는 서버보다 끝나는 작업에서 쓸모 있는 값이다. 재기 전에 꺼진 것은 뺀다.
        let mut q = store.db.prepare_cached(
            "SELECT \"end\" - start, cpu_sec, cpu_max, mem_max, start FROM run
             WHERE item = ? AND \"end\" IS NOT NULL AND cpu_sec > 0 ORDER BY start DESC LIMIT 50",
        )?;
        let runs = q.query_map([id], |r| {
            Ok([r.get::<_, i64>(0)? as f64, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, i64>(4)? as f64])
        })?;
        let runs: Vec<[f64; 5]> = runs.collect::<Result<_, _>>()?;
        if !runs.is_empty() {
            let max = |i: usize| runs.iter().map(|r| r[i]).fold(0.0, f64::max);
            writeln!(
                out,
                "- 최근 {}번 실행: 걸린 시간은 보통 {}, 최대 {}. CPU는 보통 최고 {:.0}%, 메모리는 보통 최고 {}, 최대 {}. 마지막 실행 {}",
                runs.len(),
                span(median(&runs, 0)),
                span(max(0)),
                median(&runs, 2),
                gb(median(&runs, 3)),
                gb(max(3)),
                clock(runs[0][4] as i64)
            )?;
        }
    }
    if found.len() > 12 {
        writeln!(out, "그 밖에 {}개가 더 있습니다. 이름을 더 자세히 적어 주세요.", found.len() - 12)?;
    }
    Ok(out)
}

pub fn history(name: &str, hours: f64) -> Result<String> {
    let store = Store::read_only()?;
    let found = find(&store, name)?;
    if found.len() > 1 {
        let exact: Vec<_> = found.iter().filter(|(_, k)| k.title() == name).collect();
        if exact.len() != 1 {
            let names: Vec<String> = found.iter().take(20).map(|(_, k)| format!("- {}", k.title())).collect();
            return Ok(format!("여러 개가 맞습니다. 하나를 골라 전체 이름으로 다시 물어보세요.\n{}", names.join("\n")));
        }
    }
    let (id, key) = found.iter().find(|(_, k)| k.title() == name).or(found.first()).context("찾지 못했습니다")?;
    let until = store::now();
    let hours = hours.clamp(0.1, 24.0 * 14.0);
    let since = until - (hours * 3600.0) as i64;
    // 답이 60줄을 넘지 않게 묶는다.
    let step = ((until - since) / 60 / 60 + 1) * 60;
    let mut q = store.db.prepare_cached(
        "SELECT t / ?1 * ?1, AVG(cpu), MAX(cpu_max), AVG(mem), MAX(mem_max), AVG(io), AVG(net)
         FROM usage WHERE item = ?2 AND t >= ?3 GROUP BY 1 ORDER BY 1",
    )?;
    let mut rows = q.query(params![step, id, since])?;
    let mut out = format!(
        "{} ({}분 단위)\n시각 | CPU 평균/최고 | 메모리 평균/최고 | 디스크 I/O | 네트워크\n",
        key.title(),
        step / 60
    );
    let mut last: Option<i64> = None;
    while let Some(r) = rows.next()? {
        let t: i64 = r.get(0)?;
        if last.is_some_and(|l| t - l > step) {
            writeln!(out, "(이 사이에는 실행 중이 아니었거나 기록이 없습니다)")?;
        }
        last = Some(t);
        writeln!(
            out,
            "{} | {:.1}/{:.0}% | {}/{} | {}/s | {}/s",
            clock(t),
            r.get::<_, f64>(1)?,
            r.get::<_, f64>(2)?,
            gb(r.get(3)?),
            gb(r.get(4)?),
            size(r.get(5)?),
            size(r.get(6)?)
        )?;
    }
    if last.is_none() {
        writeln!(out, "이 기간에는 기록이 없습니다.")?;
    }
    Ok(out)
}

fn list_usage(store: &Store, out: &mut String, sql: &str, a: i64, b: i64, n: i64) -> Result<usize> {
    let mut q = store.db.prepare(sql)?;
    let mut rows = q.query(params![a, b, n])?;
    let mut count = 0;
    while let Some(r) = rows.next()? {
        let key = key_of(store, r.get(0)?)?;
        let (io, net): (f64, f64) = (r.get(4)?, r.get(5)?);
        write!(
            out,
            "- {}: CPU {:.1}%(최고 {:.0}%), 메모리 {}",
            key.title(),
            r.get::<_, f64>(1)?,
            r.get::<_, f64>(2)?,
            gb(r.get(3)?)
        )?;
        if key.kind == Kind::Docker {
            write!(out, ", 네트워크 {}/s, 디스크 {}/s", size(net), size(io))?;
        } else if io >= BUSY_IO {
            write!(out, ", 읽고 쓰기 {}/s", size(io))?;
        }
        writeln!(out)?;
        count += 1;
    }
    Ok(count)
}

fn key_of(store: &Store, id: i64) -> Result<Key> {
    let mut q = store.db.prepare_cached("SELECT kind, place, name FROM item WHERE id = ?")?;
    Ok(q.query_row([id], |r| {
        Ok(Key { kind: Kind::parse(&r.get::<_, String>(0)?), place: r.get(1)?, name: r.get(2)? })
    })?)
}

/// 낱말이 모두 들어간 이름을 찾는다. 최근에 기록된 것부터.
fn find(store: &Store, name: &str) -> Result<Vec<(i64, Key)>> {
    let words: Vec<String> = name.to_lowercase().split_whitespace().map(str::to_owned).collect();
    if words.is_empty() {
        bail!("찾을 이름을 적어 주세요");
    }
    let mut q = store
        .db
        .prepare("SELECT id, kind, place, name FROM item ORDER BY (SELECT MAX(t) FROM usage WHERE item = id) DESC")?;
    let rows = q.query_map([], |r| {
        let kind: String = r.get(1)?;
        Ok((r.get(0)?, Key { kind: Kind::parse(&kind), place: r.get(2)?, name: r.get(3)? }))
    })?;
    let all: Vec<(i64, Key)> = rows.collect::<Result<_, _>>()?;
    let found: Vec<_> = all
        .into_iter()
        .filter(|(_, k)| {
            let title = k.title().to_lowercase();
            words.iter().all(|w| title.contains(w))
        })
        .collect();
    if found.is_empty() {
        bail!("「{name}」이 들어간 이름의 기록이 없습니다");
    }
    Ok(found)
}

fn gaps(store: &Store, since: i64, until: i64) -> Result<Vec<(i64, i64)>> {
    let mut q = store.db.prepare_cached("SELECT t FROM total WHERE t >= ? ORDER BY t")?;
    let times: Vec<i64> = q.query_map([since], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    // 첫 기록보다 앞은 Moonlet을 쓰기 전일 수 있어 세지 않는다.
    for w in times.windows(2).filter(|w| w[1] - w[0] > 180) {
        out.push((w[0] + 60, w[1]));
    }
    if let Some(last) = times.last().filter(|l| until - **l > 240) {
        out.push((last + 60, until));
    }
    Ok(out)
}

fn stale(live: &Live, t: i64) -> Option<String> {
    (t - live.t > STALE_SECS).then(|| {
        format!("주의: 수집기가 멈춰 있습니다. 마지막 기록은 {}이고, 아래는 지금 값이 아닙니다.", clock(live.t))
    })
}

fn describe(e: &Event) -> String {
    format!("[{}] {}{}", when(e), what(e), most(e))
}

/// 그 시간에 많이 쓴 것. 없으면 비어 있다.
pub fn most(e: &Event) -> String {
    let who = e.who.as_ref().filter(|_| e.what != What::Relaunched);
    who.map(|w| format!(". 많이 쓴 것: {w}")).unwrap_or_default()
}

/// 무슨 일이었는가.
pub fn what(e: &Event) -> String {
    let who = e.item.as_ref().map(Key::title).unwrap_or_default();
    let usual = |f: fn(f64) -> String| e.usual_hi.map(|h| format!("(평소 {} 이하)", f(h))).unwrap_or_default();
    let rate = |v: f64| format!("{}/s", size(v));
    match e.what {
        What::Cpu => format!("{who}: CPU 최고 {}{}", pct(e.peak), usual(pct)),
        What::Memory => format!("{who}: 메모리 최고 {}{}", gb(e.peak), usual(gb)),
        What::Growing => format!("{who}: 메모리가 {}에서 {}로 계속 늘었음", gb(e.first), gb(e.peak)),
        What::Net => format!("{who}: 네트워크 최고 {}{}", rate(e.peak), usual(rate)),
        What::Io => format!("{who}: 디스크 최고 {}{}", rate(e.peak), usual(rate)),
        What::Restarted if e.peak - e.first > 1.0 => {
            format!("{who}: 컨테이너가 {:.0}번 다시 시작됨(누적 {:.0}번)", e.peak - e.first, e.peak)
        }
        What::Restarted => format!("{who}: 컨테이너가 다시 시작됨(누적 {:.0}번)", e.peak),
        What::Relaunched => format!(
            "{who}: {} 프로그램이 바로 꺼지고 다시 켜지기를 반복함(1분에 약 {:.0}번)",
            e.who.as_deref().unwrap_or("같은"),
            e.peak
        ),
        What::PcCpu => format!("PC 전체: CPU 최고 {}", pct(e.peak)),
        What::PcMemory => format!("PC 전체: 메모리 최고 {}", pct(e.peak)),
    }
}

pub fn when(e: &Event) -> String {
    match e.end {
        Some(end) if end == e.start => clock(e.start),
        Some(end) => format!("{}~{}", clock(e.start), clock(end)),
        None => format!("{}부터 계속되는 중", clock(e.start)),
    }
}

pub fn pct(v: f64) -> String {
    if v < 10.0 { format!("{v:.1}%") } else { format!("{v:.0}%") }
}

fn item(i: &LiveItem) -> String {
    let u = &i.usage;
    let mut s = format!("{}: CPU {:.1}%, 메모리 {}", u.key.title(), u.cpu, gb(mb(u.mem)));
    if u.key.kind == Kind::Docker {
        let _ = write!(s, ", 네트워크 {}/s, 디스크 {}/s", size(u.net), size(u.io));
    } else if u.io >= BUSY_IO {
        let _ = write!(s, ", 읽고 쓰기 {}/s", size(u.io));
    }
    match &i.usual {
        Some(b) => s + &format!(" [평소 {}]", range(b)),
        None => s,
    }
}

fn range(b: &Baseline) -> String {
    let from = if b.borrowed { ", 다른 worktree의 같은 작업 기준" } else { "" };
    format!("CPU {:.1}~{:.1}%, 메모리 {}~{}{from}", b.cpu.lo, b.cpu.hi, gb(b.mem.lo), gb(b.mem.hi))
}

fn median(rows: &[[f64; 5]], i: usize) -> f64 {
    let mut v: Vec<f64> = rows.iter().map(|r| r[i]).collect();
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

pub fn gb(mb: f64) -> String {
    if mb < 1000.0 { format!("{mb:.0}MB") } else { format!("{:.1}GB", mb / 1024.0) }
}

pub fn size(bytes: f64) -> String {
    if bytes < 1_048_576.0 { format!("{:.0}KB", bytes / 1024.0) } else { format!("{:.1}MB", bytes / 1_048_576.0) }
}

pub fn span(secs: f64) -> String {
    match secs as i64 {
        s @ 0..60 => format!("{s}초"),
        s @ 60..3600 => format!("{}분 {}초", s / 60, s % 60),
        s => format!("{}시간 {}분", s / 3600, s % 3600 / 60),
    }
}

pub fn clock(t: i64) -> String {
    let Ok(ts) = Timestamp::from_second(t) else {
        return "알 수 없는 시각".into();
    };
    let z = ts.to_zoned_datetime(TimeZone::system());
    let today = ZonedDateTime::now().date();
    if z.date() == today { z.strftime("%H:%M").to_string() } else { z.strftime("%m-%d %H:%M").to_string() }
}

/// `14:20`이나 `2026-12-24 14:20`. 날짜가 없고 아직 오지 않은 시각이면 어제로 본다.
fn parse_time(s: &str) -> Result<i64> {
    let s = s.trim();
    let now = ZonedDateTime::now();
    if let Ok(d) = civil::DateTime::strptime("%Y-%m-%d %H:%M", s) {
        return Ok(d.to_zoned_datetime(TimeZone::system())?.timestamp().as_second());
    }
    let time = civil::Time::strptime("%H:%M", s).context("시각은 `14:20`이나 `2026-12-24 14:20`처럼 적어 주세요")?;
    let mut z = now.date().to_datetime(time).to_zoned_datetime(TimeZone::system())?;
    if z > now {
        z = z.checked_sub(1.day())?;
    }
    Ok(z.timestamp().as_second())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 시각을_읽는다() {
        let t = parse_time("2026-12-24 14:20").unwrap();
        assert!(clock(t).ends_with("14:20"));
        let t = parse_time("23:59").unwrap();
        assert!(t <= store::now() && store::now() - t < 86_460);
        assert!(parse_time("두 시쯤").is_err());
    }
}
