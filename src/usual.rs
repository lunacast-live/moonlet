//! 「평소에 이만큼 쓰는가」를 지난 기록에서 계산한다.

use std::collections::{HashMap, HashSet};

use anyhow::Result;

use crate::group::{Key, Kind};
use crate::store::{Baseline, Range, Store, now};

const DAYS: i64 = 7;
/// 이보다 기록이 짧으면 평소를 모른다고 한다.
pub const ENOUGH_MINUTES: usize = 60;
/// 이상했던 시간은 평소로 배우지 않는다. 다만 며칠째 그대로면 새 평소로 받아들인다.
const FORGIVE_AFTER_DAYS: i64 = 3;

#[derive(Default)]
pub struct Usual {
    own: HashMap<Key, Baseline>,
    /// 자리와 상관없이 같은 종류의 작업끼리.
    shared: HashMap<(Kind, String), Baseline>,
}

impl Usual {
    pub fn learn(store: &Store) -> Result<Self> {
        let t = now();
        let since = t - DAYS * 86_400;
        let mut keys: HashMap<i64, Key> = HashMap::new();
        let mut q = store.db.prepare_cached("SELECT id, kind, place, name FROM item")?;
        let rows = q.query_map([], |r| {
            let kind: String = r.get(1)?;
            Ok((r.get(0)?, Key { kind: Kind::parse(&kind), place: r.get(2)?, name: r.get(3)? }))
        })?;
        for row in rows {
            let (id, key) = row?;
            keys.insert(id, key);
        }

        // 계속 늘기만 한 메모리는 오래돼도 평소로 받아들이지 않는다.
        let mut odd: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
        let mut q = store.db.prepare_cached(
            "SELECT item, start, COALESCE(\"end\", ?1) FROM event
             WHERE item IS NOT NULL AND COALESCE(\"end\", ?1) >= ?2 AND (what = 'growing' OR start >= ?3)",
        )?;
        let rows = q.query_map([t, since, t - FORGIVE_AFTER_DAYS * 86_400], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (item, a, b) = row?;
            // 사건으로 판정되기 전의 몇 분도 이미 평소가 아니다.
            odd.entry(item).or_default().push((a - 120, b));
        }

        let mut out = Self::default();
        let mut shared: HashMap<(Kind, String), (Values, HashSet<i64>)> = HashMap::new();
        let mut q = store.db.prepare_cached("SELECT t, cpu, mem, io, net FROM usage WHERE item = ? AND t >= ?")?;
        for (id, key) in keys {
            let skip = odd.get(&id);
            let mut values = Values::default();
            let mut times = HashSet::new();
            let mut rows = q.query([id, since])?;
            while let Some(r) = rows.next()? {
                let t: i64 = r.get(0)?;
                if skip.is_some_and(|s| s.iter().any(|(a, b)| (*a..=*b).contains(&t))) {
                    continue;
                }
                times.insert(t);
                for (i, v) in values.iter_mut().enumerate() {
                    v.push(r.get::<_, f64>(i + 1)? as f32);
                }
            }
            // 에이전트 세션은 worktree마다 개수가 달라 서로 비교하지 않는다.
            if matches!(key.kind, Kind::Dev | Kind::Docker) {
                let (all, seen) = shared.entry((key.kind, key.name.clone())).or_default();
                seen.extend(&times);
                for (a, v) in all.iter_mut().zip(&values) {
                    a.extend_from_slice(v);
                }
            }
            if let Some(b) = baseline(&mut values, times.len(), false) {
                out.own.insert(key, b);
            }
        }
        for (k, (mut values, seen)) in shared {
            if let Some(b) = baseline(&mut values, seen.len(), true) {
                out.shared.insert(k, b);
            }
        }
        Ok(out)
    }

    pub fn of(&self, key: &Key) -> Option<Baseline> {
        self.own.get(key).or_else(|| self.shared.get(&(key.kind, key.name.clone()))).copied()
    }
}

/// CPU, 메모리, I/O, 네트워크 순서.
type Values = [Vec<f32>; 4];

/// `minutes`는 실제로 지나간 시간이다. 여럿을 합칠 때 같은 1분을 여러 번 세지 않는다.
fn baseline(values: &mut Values, minutes: usize, borrowed: bool) -> Option<Baseline> {
    if minutes < ENOUGH_MINUTES {
        return None;
    }
    let [cpu, mem, io, net] = values.each_mut().map(|v| range(v));
    Some(Baseline { cpu, mem, io, net, minutes: minutes as u32, borrowed })
}

/// 양 끝의 드문 값은 버린다.
pub fn range(v: &mut [f32]) -> Range {
    v.sort_unstable_by(f32::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize] as f64;
    Range { lo: at(0.05), hi: at(0.98) }
}
