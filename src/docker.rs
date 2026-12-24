//! 실행 중인 컨테이너의 사용량을 읽는다. 도커가 멈춰도 다른 수집이 기다리지 않도록 스레드를 나눈다.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bollard::Docker;
use bollard::models::ContainerStatsResponse;
use bollard::query_parameters::{
    InspectContainerOptions, ListContainersOptions, StatsOptionsBuilder, StopContainerOptions, TopOptionsBuilder,
};
use futures_util::StreamExt;
use tokio::time::timeout;

use crate::group::{Key, Kind, Usage};
use crate::role;
use crate::store::More;

const EVERY: Duration = Duration::from_secs(10);
const WHEN_OFF: Duration = Duration::from_secs(30);
const LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct Snapshot {
    pub at: Option<Instant>,
    pub usages: Vec<Usage>,
    /// 컨테이너별 재시작 횟수.
    pub restarts: Vec<(Key, i64)>,
    /// 연 포트, 켜진 시각, 컨테이너 ID.
    pub more: HashMap<Key, More>,
}

impl Snapshot {
    /// 오래된 값을 지금 값처럼 쓰지 않는다.
    pub fn fresh(&self) -> bool {
        self.at.is_some_and(|t| t.elapsed() < Duration::from_secs(35))
    }
}

pub type Shared = Arc<Mutex<Snapshot>>;

pub fn watch() -> Result<Shared> {
    let shared = Shared::default();
    let out = shared.clone();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    std::thread::Builder::new().name("docker".into()).spawn(move || {
        rt.block_on(async {
            let mut docker = None;
            let mut before = HashMap::new();
            loop {
                let wait = match read(&mut docker, &mut before).await {
                    Ok(snapshot) => {
                        if let Ok(mut s) = out.lock() {
                            *s = snapshot;
                        }
                        EVERY
                    }
                    Err(_) => {
                        // 도커가 꺼져 있는 것은 오류가 아니다. 켜 주지 않고 가끔 다시 확인한다.
                        docker = None;
                        before.clear();
                        WHEN_OFF
                    }
                };
                tokio::time::sleep(wait).await;
            }
        })
    })?;
    Ok(shared)
}

/// 컨테이너 안에서 도는 프로세스.
#[derive(Clone, Debug, PartialEq)]
pub struct Inner {
    pub name: String,
    pub mem: u64,
}

async fn connect() -> Result<Docker> {
    let d = Docker::connect_with_named_pipe_defaults()?;
    Ok(timeout(LIMIT, d.negotiate_version()).await??)
}

/// 컨테이너를 멈추고 멈춘 수를 돌려준다. 정리할 시간을 주므로 십여 초 걸릴 수 있다.
pub fn stop(ids: &[String]) -> Result<usize> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
        let docker = connect().await?;
        let one = |id: &String| {
            let (docker, id) = (docker.clone(), id.clone());
            async move {
                let stop = docker.stop_container(&id, None::<StopContainerOptions>);
                matches!(timeout(Duration::from_secs(60), stop).await, Ok(Ok(_)))
            }
        };
        Ok(futures_util::future::join_all(ids.iter().map(one)).await.into_iter().filter(|ok| *ok).count())
    })
}

/// 컨테이너 안의 프로세스. 명령줄은 비밀이 섞일 수 있어 받지 않고 프로그램 이름만 받는다.
pub fn inside(ids: &[String]) -> Result<Vec<Inner>> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
        let docker = connect().await?;
        let mut out = Vec::new();
        for id in ids {
            let options = TopOptionsBuilder::default().ps_args("-eo pid,rss,comm").build();
            let top = timeout(LIMIT, docker.top_processes(id, Some(options))).await??;
            out.extend(top.processes.unwrap_or_default().iter().filter_map(|row| inner(row)));
        }
        out.sort_by_key(|p| std::cmp::Reverse(p.mem));
        Ok(out)
    })
}

fn inner(row: &[String]) -> Option<Inner> {
    let [_, rss, name @ ..] = row else { return None };
    // KB 단위로 온다.
    Some(Inner { name: name.join(" "), mem: rss.parse::<u64>().ok()? * 1024 })
}

struct Counter {
    at: Instant,
    cpu: u64,
    net: u64,
    io: u64,
}

async fn read(docker: &mut Option<Docker>, before: &mut HashMap<String, Counter>) -> Result<Snapshot> {
    if docker.is_none() {
        *docker = Some(connect().await?);
    }
    let docker = docker.as_ref().context("연결 없음")?;
    let list = timeout(LIMIT, docker.list_containers(None::<ListContainersOptions>)).await??;
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;

    let mut snapshot = Snapshot { at: Some(Instant::now()), ..Default::default() };
    let mut seen = Vec::new();
    for c in list {
        let Some(id) = c.id else { continue };
        let labels = c.labels.unwrap_or_default();
        let label = |k: &str| labels.get(k).filter(|v| !v.is_empty());
        let given = c.names.and_then(|n| n.into_iter().next()).unwrap_or_default();
        let name = label("com.docker.compose.service").cloned();
        let name = name.unwrap_or_else(|| given.trim_start_matches('/').to_owned());
        // Compose로 띄웠으면 띄운 폴더의 worktree에 묶고, 못 찾으면 프로젝트 이름을 쓴다.
        let place = label("com.docker.compose.project.working_dir")
            .and_then(|d| role::place(Path::new(d)))
            .map(|p| p.label)
            .or_else(|| label("com.docker.compose.project").cloned())
            .unwrap_or_default();
        let key = Key { kind: Kind::Docker, place, name };
        let more = snapshot.more.entry(key.clone()).or_default();
        more.containers.push(id.clone());
        more.ports.extend(c.ports.iter().flatten().filter_map(|p| p.public_port));
        more.ports.sort_unstable();
        more.ports.dedup();

        let options = StatsOptionsBuilder::default().stream(false).one_shot(true).build();
        let mut stream = docker.stats(&id, Some(options));
        let Ok(Some(Ok(stats))) = timeout(LIMIT, stream.next()).await else {
            continue;
        };
        let now = Counter { at: Instant::now(), cpu: cpu(&stats), net: net(&stats), io: io(&stats) };
        if let Some(old) = before.get(&id) {
            let secs = now.at.duration_since(old.at).as_secs_f64().max(0.1);
            let rate = |now: u64, old: u64| since(now, old) as f64 / secs;
            snapshot.usages.push(Usage {
                key: key.clone(),
                // 다른 프로세스와 같은 기준으로, PC 전체를 100으로 본다.
                cpu: (rate(now.cpu, old.cpu) / 1e9 / cpus * 100.0).min(100.0),
                mem: memory(&stats),
                io: rate(now.io, old.io),
                net: rate(now.net, old.net),
                procs: 1,
                ..Default::default()
            });
        }
        before.insert(id.clone(), now);

        let inspect = docker.inspect_container(&id, None::<InspectContainerOptions>);
        if let Ok(Ok(info)) = timeout(LIMIT, inspect).await {
            let started = info.state.and_then(|s| s.started_at).and_then(|t| t.parse::<jiff::Timestamp>().ok());
            if let Some(m) = snapshot.more.get_mut(&key) {
                m.started = m.started.into_iter().chain(started.map(|t| t.as_second())).min();
            }
            snapshot.restarts.push((key, info.restart_count.unwrap_or(0)));
        }
        seen.push(id);
    }
    before.retain(|id, _| seen.contains(id));
    Ok(snapshot)
}

/// 컨테이너가 다시 시작되면 0부터 다시 센다. 그때는 다시 시작한 뒤에 쓴 양만 안다.
fn since(now: u64, old: u64) -> u64 {
    now.checked_sub(old).unwrap_or(now)
}

fn cpu(s: &ContainerStatsResponse) -> u64 {
    let usage = s.cpu_stats.as_ref().and_then(|c| c.cpu_usage.as_ref());
    usage.and_then(|u| u.total_usage).unwrap_or(0)
}

/// 되돌릴 수 있는 파일 캐시를 뺀다. `docker stats`와 같은 계산이다.
fn memory(s: &ContainerStatsResponse) -> u64 {
    let Some(m) = &s.memory_stats else { return 0 };
    let cache = m.stats.as_ref().and_then(|x| x.get("inactive_file").copied()).unwrap_or(0);
    m.usage.unwrap_or(0).saturating_sub(cache)
}

fn net(s: &ContainerStatsResponse) -> u64 {
    let all = s.networks.iter().flat_map(|n| n.values());
    all.map(|n| n.rx_bytes.unwrap_or(0) + n.tx_bytes.unwrap_or(0)).sum()
}

fn io(s: &ContainerStatsResponse) -> u64 {
    let entries = s.blkio_stats.as_ref().and_then(|b| b.io_service_bytes_recursive.as_ref());
    entries
        .into_iter()
        .flatten()
        .filter(|e| e.op.as_deref().is_some_and(|o| o.eq_ignore_ascii_case("read") || o.eq_ignore_ascii_case("write")))
        .map(|e| e.value.unwrap_or(0))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 다시_시작한_컨테이너도_쓴_만큼_센다() {
        assert_eq!(since(700, 500), 200);
        assert_eq!(since(80, 500), 80);
    }

    #[test]
    fn 컨테이너_안의_프로세스를_읽는다() {
        let row = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(inner(&row("12 2048 redis-server")), Some(Inner { name: "redis-server".into(), mem: 2 << 20 }));
        assert_eq!(inner(&row("12 - sh")), None);
        assert_eq!(inner(&row("12")), None);
    }
}
