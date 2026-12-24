//! 기록 파일. 수집기 하나만 쓰고, 나머지는 읽기만 한다.

use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

use anyhow::{Context, Result};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::group::{Key, Kind, Usage};

const KEEP_USAGE_DAYS: i64 = 14;
const KEEP_TOTAL_DAYS: i64 = 90;
const KEEP_DETAIL_DAYS: i64 = 3;

/// `%LOCALAPPDATA%`에 두지 않는다. 스토어 방식으로 설치된 앱에서 실행하면 그 앱만 보는
/// 사본으로 갈라져, 수집기와 조회하는 쪽이 서로 다른 파일을 보게 된다.
pub fn folder() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("MOONLET_DIR") {
        return Ok(dir.into());
    }
    Ok(std::env::home_dir().context("사용자 폴더를 찾지 못했습니다")?.join(".moonlet"))
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_second()
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Range {
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Baseline {
    pub cpu: Range,
    /// MB
    pub mem: Range,
    /// 초당 바이트
    pub io: Range,
    pub net: Range,
    /// 근거가 된 기록의 길이.
    pub minutes: u32,
    /// 자기 기록이 모자라 다른 worktree의 같은 작업과 비교했다.
    pub borrowed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveItem {
    #[serde(flatten)]
    pub usage: Usage,
    pub usual: Option<Baseline>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Live {
    pub t: i64,
    pub cpu: f64,
    pub mem_used: u64,
    pub mem_total: u64,
    pub gpu: f64,
    pub disk: f64,
    /// 가장 바쁜 디스크의 드라이브.
    #[serde(default)]
    pub disk_name: String,
    pub net: f64,
    pub docker: bool,
    pub items: Vec<LiveItem>,
}

#[derive(Clone, Debug, Default)]
pub struct Minute {
    pub cpu: f64,
    pub cpu_max: f64,
    pub mem: f64,
    pub mem_max: f64,
    pub io: f64,
    pub net: f64,
    pub procs: u32,
}

#[derive(Clone, Debug, Default)]
pub struct TotalMinute {
    pub cpu: f64,
    pub cpu_max: f64,
    pub mem: f64,
    pub mem_max: f64,
    pub gpu: f64,
    pub disk: f64,
    pub net: f64,
    pub self_cpu: f64,
    pub self_mem: f64,
}

/// 무엇이 평소와 달랐는가.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum What {
    Cpu,
    Memory,
    /// 평소 범위와 상관없이 계속 늘기만 한다.
    Growing,
    Net,
    Io,
    Restarted,
    /// 같은 프로그램이 켜지자마자 꺼지기를 되풀이한다. `peak`는 1분에 켜진 횟수, `who`는 그 프로그램이다.
    Relaunched,
    PcCpu,
    PcMemory,
}

impl What {
    pub const ALL: [What; 9] = [
        What::Cpu,
        What::Memory,
        What::Growing,
        What::Net,
        What::Io,
        What::Restarted,
        What::Relaunched,
        What::PcCpu,
        What::PcMemory,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            What::Cpu => "cpu",
            What::Memory => "memory",
            What::Growing => "growing",
            What::Net => "net",
            What::Io => "io",
            What::Restarted => "restarted",
            What::Relaunched => "relaunched",
            What::PcCpu => "pc_cpu",
            What::PcMemory => "pc_memory",
        }
    }

    pub fn parse(s: &str) -> Option<What> {
        What::ALL.into_iter().find(|w| w.as_str() == s)
    }
}

#[derive(Clone, Debug)]
pub struct Event {
    pub item: Option<Key>,
    pub what: What,
    pub start: i64,
    pub end: Option<i64>,
    pub usual_hi: Option<f64>,
    pub first: f64,
    pub peak: f64,
    /// PC 전체가 바빴을 때 그 시간에 가장 많이 쓴 것들. 되풀이해 켜진 일에서는 켜진 프로그램.
    pub who: Option<String>,
}

pub struct Store {
    pub db: Connection,
    ids: HashMap<Key, i64>,
}

impl Store {
    pub fn create() -> Result<Self> {
        let dir = folder()?;
        std::fs::create_dir_all(&dir)?;
        Self::init(Connection::open(dir.join("moonlet.db"))?)
    }

    pub fn init(db: Connection) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS item(
               id INTEGER PRIMARY KEY, kind TEXT NOT NULL, place TEXT NOT NULL, name TEXT NOT NULL,
               UNIQUE(kind, place, name));
             CREATE TABLE IF NOT EXISTS total(
               t INTEGER PRIMARY KEY, cpu REAL, cpu_max REAL, mem REAL, mem_max REAL,
               gpu REAL, disk REAL, net REAL, self_cpu REAL, self_mem REAL);
             CREATE TABLE IF NOT EXISTS usage(
               t INTEGER, item INTEGER, cpu REAL, cpu_max REAL, mem REAL, mem_max REAL,
               io REAL, net REAL, procs INTEGER, PRIMARY KEY(item, t)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS usage_t ON usage(t);
             CREATE TABLE IF NOT EXISTS detail(
               t INTEGER, item INTEGER, cpu REAL, mem REAL, io REAL, net REAL,
               PRIMARY KEY(t, item)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS event(
               id INTEGER PRIMARY KEY, item INTEGER, what TEXT NOT NULL, start INTEGER NOT NULL,
               \"end\" INTEGER, usual_hi REAL, first REAL, peak REAL, who TEXT);
             CREATE INDEX IF NOT EXISTS event_start ON event(start);
             CREATE TABLE IF NOT EXISTS run(
               id INTEGER PRIMARY KEY, item INTEGER NOT NULL, start INTEGER NOT NULL, \"end\" INTEGER,
               cpu_sec REAL, cpu_max REAL, mem_max REAL);
             CREATE INDEX IF NOT EXISTS run_item ON run(item, start);
             CREATE TABLE IF NOT EXISTS away(start INTEGER PRIMARY KEY, \"end\" INTEGER);
             CREATE TABLE IF NOT EXISTS live(id INTEGER PRIMARY KEY CHECK(id = 1), json TEXT NOT NULL);",
        )?;
        Ok(Self { db, ids: HashMap::new() })
    }

    /// 조회용. 기록 파일이 없으면 만들지 않고 실패한다.
    pub fn read_only() -> Result<Self> {
        let path = folder()?.join("moonlet.db");
        let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context("아직 기록이 없습니다. `moonlet record`가 실행 중인지 확인하세요")?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(Self { db, ids: HashMap::new() })
    }

    /// 앞서 갑자기 꺼졌다면 열린 채 남은 것을 마지막 기록 시각으로 닫는다.
    pub fn close_leftovers(&self) -> Result<()> {
        for table in ["event", "run", "away"] {
            self.db.execute(
                &format!(
                    "UPDATE {table} SET \"end\" = MAX(start, COALESCE((SELECT MAX(t) + 60 FROM total), start))
                     WHERE \"end\" IS NULL"
                ),
                [],
            )?;
        }
        Ok(())
    }

    pub fn id(&mut self, key: &Key) -> Result<i64> {
        if let Some(id) = self.ids.get(key) {
            return Ok(*id);
        }
        let kind = key.kind.as_str();
        self.db
            .prepare_cached("INSERT OR IGNORE INTO item(kind, place, name) VALUES(?, ?, ?)")?
            .execute(params![kind, key.place, key.name])?;
        let id = self
            .db
            .prepare_cached("SELECT id FROM item WHERE kind = ? AND place = ? AND name = ?")?
            .query_row(params![kind, key.place, key.name], |r| r.get(0))?;
        self.ids.insert(key.clone(), id);
        Ok(id)
    }

    pub fn put_minute(&mut self, t: i64, total: &TotalMinute, items: &[(Key, Minute)]) -> Result<()> {
        let ids: Vec<i64> = items.iter().map(|(k, _)| self.id(k)).collect::<Result<_>>()?;
        let tx = self.db.transaction()?;
        {
            let n = total;
            tx.prepare_cached("INSERT OR REPLACE INTO total VALUES(?,?,?,?,?,?,?,?,?,?)")?.execute(params![
                t, n.cpu, n.cpu_max, n.mem, n.mem_max, n.gpu, n.disk, n.net, n.self_cpu, n.self_mem
            ])?;
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO usage VALUES(?,?,?,?,?,?,?,?,?)")?;
            for (id, (_, m)) in ids.iter().zip(items) {
                put.execute(params![t, id, m.cpu, m.cpu_max, m.mem, m.mem_max, m.io, m.net, m.procs])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn put_detail(&mut self, t: i64, items: &[Usage]) -> Result<()> {
        let ids: Vec<i64> = items.iter().map(|u| self.id(&u.key)).collect::<Result<_>>()?;
        let tx = self.db.transaction()?;
        {
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO detail VALUES(?,?,?,?,?,?)")?;
            for (id, u) in ids.iter().zip(items) {
                put.execute(params![t, id, u.cpu, mb(u.mem), u.io, u.net])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn put_live(&self, live: &Live) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO live VALUES(1, ?)")?.execute([serde_json::to_string(live)?])?;
        Ok(())
    }

    pub fn live(&self) -> Result<Option<Live>> {
        let json: Option<String> = self.db.query_row("SELECT json FROM live", [], |r| r.get(0)).optional()?;
        Ok(json.map(|j| serde_json::from_str(&j)).transpose()?)
    }

    pub fn open_event(&mut self, e: &Event) -> Result<i64> {
        let item = e.item.as_ref().map(|k| self.id(k)).transpose()?;
        self.db.execute(
            "INSERT INTO event(item, what, start, \"end\", usual_hi, first, peak, who) VALUES(?,?,?,?,?,?,?,?)",
            params![item, e.what.as_str(), e.start, e.end, e.usual_hi, e.first, e.peak, e.who],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn update_event(&self, id: i64, peak: f64, who: Option<&str>, end: Option<i64>) -> Result<()> {
        self.db
            .prepare_cached("UPDATE event SET peak = ?, who = COALESCE(?, who), \"end\" = ? WHERE id = ?")?
            .execute(params![peak, who, end, id])?;
        Ok(())
    }

    pub fn events(&self, since: i64, until: i64) -> Result<Vec<Event>> {
        let mut q = self.db.prepare_cached(
            "SELECT i.kind, i.place, i.name, e.what, e.start, e.\"end\", e.usual_hi, e.first, e.peak, e.who
             FROM event e LEFT JOIN item i ON i.id = e.item
             WHERE e.start <= ?2 AND COALESCE(e.\"end\", ?2) >= ?1
             ORDER BY e.\"end\" IS NOT NULL, e.start DESC",
        )?;
        let rows = q.query_map([since, until], |r| {
            let kind: Option<String> = r.get(0)?;
            let item = match kind {
                Some(k) => Some(Key { kind: Kind::parse(&k), place: r.get(1)?, name: r.get(2)? }),
                None => None,
            };
            let what: String = r.get(3)?;
            Ok(What::parse(&what).map(|what| {
                Ok::<_, rusqlite::Error>(Event {
                    item,
                    what,
                    start: r.get(4)?,
                    end: r.get(5)?,
                    usual_hi: r.get(6)?,
                    first: r.get(7)?,
                    peak: r.get(8)?,
                    who: r.get(9)?,
                })
            }))
        })?;
        let mut out = Vec::new();
        for row in rows {
            if let Some(e) = row? {
                out.push(e?);
            }
        }
        Ok(out)
    }

    pub fn start_run(&mut self, key: &Key, t: i64) -> Result<i64> {
        let item = self.id(key)?;
        self.db
            .prepare_cached("INSERT INTO run(item, start, cpu_sec, cpu_max, mem_max) VALUES(?, ?, 0, 0, 0)")?
            .execute([item, t])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn end_run(&self, id: i64, end: Option<i64>, cpu_sec: f64, cpu_max: f64, mem_max: f64) -> Result<()> {
        self.db
            .prepare_cached("UPDATE run SET \"end\" = ?, cpu_sec = ?, cpu_max = ?, mem_max = ? WHERE id = ?")?
            .execute(params![end, cpu_sec, cpu_max, mem_max, id])?;
        Ok(())
    }

    /// 자리를 비우기 시작했다. 수집기가 다시 시작해 같은 자리 비움을 또 보면 이어 붙인다.
    pub fn open_away(&self, start: i64) -> Result<()> {
        self.db.execute("DELETE FROM away WHERE start >= ?", [start - 5])?;
        self.db.execute("INSERT INTO away VALUES(?, NULL)", [start])?;
        Ok(())
    }

    pub fn close_away(&self, end: i64) -> Result<()> {
        self.db.execute("UPDATE away SET \"end\" = ? WHERE \"end\" IS NULL", [end])?;
        Ok(())
    }

    /// 자리를 비운 시간들. 아직 돌아오지 않았으면 끝이 없다.
    pub fn away(&self, since: i64) -> Result<Vec<(i64, Option<i64>)>> {
        let mut q = self
            .db
            .prepare_cached("SELECT start, \"end\" FROM away WHERE COALESCE(\"end\", ?1) >= ?1 ORDER BY start")?;
        let rows = q.query_map([since], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn prune(&self) -> Result<()> {
        let day = 86_400;
        let t = now();
        self.db.execute("DELETE FROM usage WHERE t < ?", [t - KEEP_USAGE_DAYS * day])?;
        self.db.execute("DELETE FROM detail WHERE t < ?", [t - KEEP_DETAIL_DAYS * day])?;
        self.db.execute("DELETE FROM total WHERE t < ?", [t - KEEP_TOTAL_DAYS * day])?;
        self.db.execute("DELETE FROM event WHERE \"end\" < ?", [t - KEEP_TOTAL_DAYS * day])?;
        self.db.execute("DELETE FROM away WHERE \"end\" < ?", [t - KEEP_TOTAL_DAYS * day])?;
        self.db.execute("DELETE FROM run WHERE \"end\" < ?", [t - KEEP_TOTAL_DAYS * day])?;
        Ok(())
    }
}

/// 창 없이 도는 프로그램의 오류를 파일에 남긴다. 계속 실패해도 파일이 끝없이 커지지 않게 한다.
pub fn log(file: &str, message: &str) {
    let Ok(path) = folder().map(|d| d.join(file)) else {
        return;
    };
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000);
    let file = std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(path);
    if let Ok(mut f) = file {
        let _ = writeln!(f, "{} {message}", jiff::Timestamp::now());
    }
}

pub fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1_048_576.0
}
