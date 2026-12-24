//! 모든 프로세스의 CPU 시간과 메모리를 한 번의 호출로 읽는다.
//!
//! 구조체 배치는 System Informer의 phnt 헤더(MIT)를 따른다. 메모리는 작업 관리자의
//! 「메모리」와 같은 비공개 작업 집합이다.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use windows_sys::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows_sys::Win32::Foundation::{FILETIME, STATUS_INFO_LENGTH_MISMATCH};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

/// 표본 사이가 이보다 길면 절전 등으로 멈췄던 것으로 보고 비교하지 않는다.
const MAX_GAP_SECS: f64 = 35.0;

#[repr(C)]
#[derive(Clone, Copy)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// SYSTEM_PROCESS_INFORMATION에서 스레드 배열 앞까지.
#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessInfo {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private: u64,
    hard_fault_count: u32,
    threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    pid: usize,
    parent_pid: usize,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set: usize,
    working_set: usize,
    quota: [usize; 4],
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
    read_ops: i64,
    write_ops: i64,
    other_ops: i64,
    read_bytes: i64,
    write_bytes: i64,
    other_bytes: i64,
}

// 배치가 헤더와 어긋나면 컴파일이 실패한다.
const _: () = {
    assert!(std::mem::size_of::<ProcessInfo>() == 256);
    assert!(std::mem::offset_of!(ProcessInfo, image_name) == 56);
    assert!(std::mem::offset_of!(ProcessInfo, pid) == 80);
    assert!(std::mem::offset_of!(ProcessInfo, read_bytes) == 232);
};

/// Windows는 PID를 다시 쓰므로 생성 시각까지 함께 본다.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ProcId {
    pub pid: u32,
    pub created: i64,
}

impl ProcId {
    /// 켜진 시각(초). Windows는 1601년부터 100ns 단위로 센다.
    pub fn started(self) -> i64 {
        self.created / 10_000_000 - 11_644_473_600
    }
}

#[derive(Clone, Debug)]
pub struct Proc {
    pub id: ProcId,
    pub parent_pid: u32,
    pub name: String,
    /// PC 전체를 100으로 본 사용률.
    pub cpu: f64,
    pub mem: u64,
    /// 초당 읽고 쓴 바이트. 디스크 외의 I/O도 섞인다.
    pub io: f64,
    /// Windows의 기본 우선순위. 보통은 8이다.
    pub priority: i32,
}

#[derive(Clone, Debug, Default)]
pub struct Totals {
    pub cpu: f64,
    pub mem_used: u64,
    pub mem_total: u64,
    /// 프로그램들이 쓰겠다고 예약한 메모리와 그 한도. 한도가 차면 여유가 있어 보여도 프로그램이 꺼진다.
    pub commit_used: u64,
    pub commit_total: u64,
}

pub struct Sample {
    pub totals: Totals,
    pub procs: Vec<Proc>,
}

struct Raw {
    id: ProcId,
    parent_pid: u32,
    name: String,
    cpu_time: i64,
    mem: u64,
    io_bytes: i64,
    priority: i32,
}

struct Previous {
    at: Instant,
    idle: u64,
    busy_and_idle: u64,
    procs: HashMap<ProcId, (i64, i64)>,
}

pub struct Sampler {
    // 구조체가 8바이트 정렬이라 u64로 잡는다.
    buffer: Vec<u64>,
    previous: Option<Previous>,
    cpus: f64,
}

impl Default for Sampler {
    fn default() -> Self {
        Self::new()
    }
}

impl Sampler {
    pub fn new() -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        Self { buffer: vec![0; 128 * 1024], previous: None, cpus }
    }

    /// 비교할 앞 표본이 없으면 `None`을 돌려준다. 0%로 꾸며 내지 않는다.
    pub fn sample(&mut self) -> Result<Option<Sample>> {
        let raws = self.read_processes()?;
        let now = Instant::now();
        let (idle, busy_and_idle) = system_times()?;
        let memory = memory()?;

        let procs = raws.iter().map(|r| (r.id, (r.cpu_time, r.io_bytes))).collect();
        let current = Previous { at: now, idle, busy_and_idle, procs };
        let Some(before) = self.previous.replace(current) else {
            return Ok(None);
        };

        let secs = now.duration_since(before.at).as_secs_f64();
        if !(0.05..=MAX_GAP_SECS).contains(&secs) {
            return Ok(None);
        }
        let all = busy_and_idle.saturating_sub(before.busy_and_idle) as f64;
        let idle = idle.saturating_sub(before.idle) as f64;
        let cpu = if all > 0.0 { ((all - idle) / all * 100.0).clamp(0.0, 100.0) } else { 0.0 };

        // 100ns 단위의 CPU 시간을 비율로 바꾼다.
        let scale = 100.0 / (secs * 1e7 * self.cpus);
        let procs = raws
            .into_iter()
            .map(|r| {
                // 앞 표본에 없던 프로세스는 그 사이에 생겼으므로 쓴 시간이 모두 이번 몫이다.
                let (cpu0, io0) = before.procs.get(&r.id).copied().unwrap_or((0, 0));
                Proc {
                    id: r.id,
                    parent_pid: r.parent_pid,
                    name: r.name,
                    cpu: ((r.cpu_time - cpu0).max(0) as f64 * scale).min(100.0),
                    mem: r.mem,
                    io: (r.io_bytes - io0).max(0) as f64 / secs,
                    priority: r.priority,
                }
            })
            .collect();
        Ok(Some(Sample { totals: Totals { cpu, ..memory }, procs }))
    }

    fn read_processes(&mut self) -> Result<Vec<Raw>> {
        let used = loop {
            let bytes = (self.buffer.len() * 8) as u32;
            let mut needed = 0u32;
            // SAFETY: 버퍼의 실제 크기를 함께 넘긴다.
            let status = unsafe {
                NtQuerySystemInformation(SystemProcessInformation, self.buffer.as_mut_ptr().cast(), bytes, &mut needed)
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                // 그 사이 프로세스가 늘 수 있어 여유를 둔다.
                self.buffer.resize((needed.max(bytes) as usize / 8) * 5 / 4 + 1024, 0);
                continue;
            }
            if status < 0 {
                bail!("프로세스 목록을 읽지 못했습니다(NTSTATUS {status:#x})");
            }
            break needed as usize;
        };

        let base = self.buffer.as_ptr().cast::<u8>();
        let end = base as usize + used.min(self.buffer.len() * 8);
        let mut out = Vec::with_capacity(700);
        let mut at = base as usize;
        while at + size_of::<ProcessInfo>() <= end {
            // SAFETY: 구조체 전체가 버퍼 안에 있음을 바로 위에서 확인했다.
            let info = unsafe { std::ptr::read_unaligned(at as *const ProcessInfo) };
            // PID 0은 유휴 시간이라 사용량이 아니다.
            if info.pid != 0 {
                let text = info.image_name;
                let start = text.buffer as usize;
                let name = if start >= base as usize && start + text.length as usize <= end {
                    // SAFETY: 이름이 버퍼 안을 가리키는지 확인했다.
                    let wide = unsafe { std::slice::from_raw_parts(text.buffer, text.length as usize / 2) };
                    String::from_utf16_lossy(wide)
                } else {
                    String::from("알 수 없음")
                };
                out.push(Raw {
                    id: ProcId { pid: info.pid as u32, created: info.create_time },
                    parent_pid: info.parent_pid as u32,
                    name,
                    cpu_time: info.user_time + info.kernel_time,
                    mem: info.working_set_private,
                    io_bytes: info.read_bytes + info.write_bytes,
                    priority: info.base_priority,
                });
            }
            if info.next_entry_offset == 0 {
                break;
            }
            at += info.next_entry_offset as usize;
        }
        if out.is_empty() {
            bail!("프로세스 목록이 비어 있습니다");
        }
        Ok(out)
    }
}

/// `parent`가 켠 `name` 가운데 `during` 동안 켜졌다가 꺼진 것의 수. 그동안 이 스레드를 붙잡는다.
pub fn count_brief(parent: u32, name: &str, during: Duration) -> Result<u32> {
    /// 0.1초 만에 꺼지는 것도 놓치지 않을 간격.
    const GAP: Duration = Duration::from_millis(25);
    let mut sampler = Sampler::new();
    let mut read = || -> Result<HashSet<ProcId>> {
        let all = sampler.read_processes()?.into_iter();
        Ok(all.filter(|r| r.parent_pid == parent && r.name == name).map(|r| r.id).collect())
    };
    let old = read()?;
    let mut alive = HashSet::new();
    let mut count = 0;
    let end = Instant::now() + during;
    while Instant::now() < end {
        std::thread::sleep(GAP);
        let now = read()?;
        count += alive.difference(&now).count() as u32;
        alive = now.difference(&old).copied().collect();
    }
    Ok(count)
}

/// 실행 파일의 위치. `\Device\HarddiskVolume3\...` 모양이다.
///
/// 프로세스를 열지 않으므로 시스템 권한으로 도는 서비스의 위치도 관리자 권한 없이 읽는다.
pub fn image_path(pid: u32) -> Option<String> {
    #[repr(C)]
    struct Query {
        pid: usize,
        name: UnicodeString,
    }
    /// SYSTEM_INFORMATION_CLASS의 SystemProcessIdInformation.
    const PROCESS_ID_INFORMATION: i32 = 88;
    let mut text = vec![0u16; 2048];
    let name = UnicodeString { length: 0, maximum_length: 4096, buffer: text.as_mut_ptr() };
    let mut q = Query { pid: pid as usize, name };
    // SAFETY: 버퍼의 실제 크기를 함께 넘기고, 버퍼는 이 함수가 끝날 때까지 살아 있다.
    let status = unsafe {
        NtQuerySystemInformation(
            PROCESS_ID_INFORMATION,
            (&raw mut q).cast(),
            size_of::<Query>() as u32,
            std::ptr::null_mut(),
        )
    };
    let len = q.name.length as usize / 2;
    (status >= 0 && len > 0).then(|| String::from_utf16_lossy(&text[..len.min(text.len())]))
}

fn system_times() -> Result<(u64, u64)> {
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    // SAFETY: 세 포인터 모두 살아 있는 지역 변수다.
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        bail!("전체 CPU 시간을 읽지 못했습니다");
    }
    let n = |t: FILETIME| (t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64;
    // 커널 시간에는 유휴 시간이 들어 있다.
    Ok((n(idle), n(kernel) + n(user)))
}

fn memory() -> Result<Totals> {
    // SAFETY: 크기를 채운 구조체를 넘긴다.
    unsafe {
        let mut m: MEMORYSTATUSEX = std::mem::zeroed();
        m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut m) == 0 {
            bail!("전체 메모리를 읽지 못했습니다");
        }
        Ok(Totals {
            cpu: 0.0,
            mem_used: m.ullTotalPhys - m.ullAvailPhys,
            mem_total: m.ullTotalPhys,
            // 이름과 달리 페이지 파일이 아니라 예약 한도다.
            commit_used: m.ullTotalPageFile.saturating_sub(m.ullAvailPageFile),
            commit_total: m.ullTotalPageFile,
        })
    }
}
