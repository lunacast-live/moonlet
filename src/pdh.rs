//! GPU, 디스크, 네트워크의 전체 값을 Windows 성능 카운터로 읽는다.

use std::collections::HashMap;

use anyhow::{Result, bail};
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW,
};

/// 100에서 자르지 않는다(pdh.h). `windows-sys`에는 이 상수가 없다.
const PDH_FMT_NOCAP100: u32 = 0x8000;

#[derive(Clone, Debug, Default)]
pub struct Rates {
    /// 가장 바쁜 엔진의 사용률.
    pub gpu: f64,
    /// 가장 바쁜 디스크의 활성 시간 비율.
    pub disk: f64,
    /// 그 디스크의 드라이브. 예: `F:`
    pub disk_name: String,
    /// 초당 주고받은 바이트.
    pub net: f64,
    pub gpus: Gpus,
    /// 커널과 드라이버가 물리 메모리에 두고 쓰는 바이트.
    pub kernel: u64,
    /// 시스템이 물리 메모리에 두고 쓰는 파일 캐시 바이트.
    pub cache: u64,
}

/// 프로세스별 GPU 사용량.
#[derive(Clone, Debug, Default)]
pub struct Gpus {
    /// PID마다 쓰고 있는 엔진의 번호와 사용률. 쓰지 않는 것은 넣지 않는다.
    used: HashMap<u32, Vec<(usize, f64)>>,
    memory: HashMap<u32, u64>,
}

impl Gpus {
    /// 여러 프로세스를 합친 사용률과 메모리. 전체 값처럼 엔진별로 더한 뒤 가장 바쁜 엔진을 고른다.
    pub fn of(&self, pids: impl Iterator<Item = u32>) -> (f64, u64) {
        let mut engines: HashMap<usize, f64> = HashMap::new();
        let mut memory = 0;
        for pid in pids {
            for (engine, v) in self.used.get(&pid).into_iter().flatten() {
                *engines.entry(*engine).or_default() += v;
            }
            memory += self.memory.get(&pid).copied().unwrap_or(0);
        }
        (engines.into_values().fold(0.0, f64::max).min(100.0), memory)
    }
}

/// `pid_1234_luid_...`에서 PID와 나머지를 나눈다.
fn instance(name: &str) -> Option<(u32, &str)> {
    let (pid, rest) = name.strip_prefix("pid_")?.split_once('_')?;
    Some((pid.parse().ok()?, rest))
}

pub struct Counters {
    query: PDH_HQUERY,
    gpu: Option<PDH_HCOUNTER>,
    gpu_memory: Option<PDH_HCOUNTER>,
    disk: Option<PDH_HCOUNTER>,
    net: Option<PDH_HCOUNTER>,
    kernel: [Option<PDH_HCOUNTER>; 2],
    cache: Option<PDH_HCOUNTER>,
    buffer: Vec<u64>,
    ready: bool,
}

impl Counters {
    pub fn open() -> Result<Self> {
        let mut query: PDH_HQUERY = std::ptr::null_mut();
        // SAFETY: 결과를 받을 지역 변수를 넘긴다.
        let status = unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) };
        if status != 0 {
            bail!("성능 카운터를 열지 못했습니다({status:#x})");
        }
        let add = |path: &str| {
            let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
            let mut counter: PDH_HCOUNTER = std::ptr::null_mut();
            // SAFETY: 0으로 끝나는 문자열과 열린 쿼리를 넘긴다.
            let ok = unsafe { PdhAddEnglishCounterW(query, wide.as_ptr(), 0, &mut counter) } == 0;
            ok.then_some(counter)
        };
        Ok(Self {
            query,
            gpu: add(r"\GPU Engine(*)\Utilization Percentage"),
            // `Dedicated Usage`는 드라이버에 따라 끝난 것까지 쌓여 실제보다 클 수 있다.
            gpu_memory: add(r"\GPU Process Memory(*)\Local Usage"),
            disk: add(r"\PhysicalDisk(*)\% Idle Time"),
            net: add(r"\Network Interface(*)\Bytes Total/sec"),
            kernel: [add(r"\Memory\Pool Nonpaged Bytes"), add(r"\Memory\Pool Paged Resident Bytes")],
            cache: add(r"\Memory\System Cache Resident Bytes"),
            buffer: Vec::new(),
            ready: false,
        })
    }

    /// 첫 호출은 비교할 앞 값이 없어 `None`이다. 실패하면 쿼리를 새로 열어야 한다.
    pub fn read(&mut self) -> Result<Option<Rates>> {
        // SAFETY: `open`에서 연 쿼리다.
        let status = unsafe { PdhCollectQueryData(self.query) };
        if status != 0 {
            bail!("성능 카운터를 읽지 못했습니다({status:#x})");
        }
        if !std::mem::replace(&mut self.ready, true) {
            return Ok(None);
        }
        // 엔진마다 프로세스 값을 더한 뒤 가장 바쁜 엔진을 고른다. 엔진끼리 더하면 100을 넘는다.
        let mut names: HashMap<String, usize> = HashMap::new();
        let mut engines: HashMap<usize, f64> = HashMap::new();
        let mut gpus = Gpus::default();
        for (name, v) in self.values(self.gpu) {
            let Some((pid, engine)) = instance(&name).filter(|_| v > 0.0) else { continue };
            let next = names.len();
            let engine = *names.entry(engine.to_owned()).or_insert(next);
            *engines.entry(engine).or_default() += v;
            gpus.used.entry(pid).or_default().push((engine, v));
        }
        for (name, v) in self.values(self.gpu_memory) {
            if let Some((pid, _)) = instance(&name).filter(|_| v > 0.0) {
                *gpus.memory.entry(pid).or_default() += v as u64;
            }
        }
        let max = |it: &mut dyn Iterator<Item = f64>| it.fold(0.0, f64::max);
        // 인스턴스 이름은 `1 F:`나 `0 C: D:`처럼 번호 뒤에 드라이브가 온다.
        let disks = self.values(self.disk).into_iter().filter(|(n, _)| n != "_Total").map(|(n, idle)| {
            let drive = n.split_once(' ').map_or(String::new(), |(_, d)| d.to_owned());
            ((100.0 - idle).clamp(0.0, 100.0), drive)
        });
        let (disk, disk_name) = disks.max_by(|a, b| a.0.total_cmp(&b.0)).unwrap_or_default();
        // 가상 어댑터는 같은 통신을 한 번 더 세므로 더하지 않고 가장 큰 것을 쓴다.
        let net = self.values(self.net);
        Ok(Some(Rates {
            gpu: max(&mut engines.into_values()).min(100.0),
            disk,
            disk_name,
            net: max(&mut net.iter().map(|(_, v)| *v)),
            gpus,
            kernel: self.kernel.iter().map(|c| value(*c)).sum::<f64>() as u64,
            cache: value(self.cache) as u64,
        }))
    }

    fn values(&mut self, counter: Option<PDH_HCOUNTER>) -> Vec<(String, f64)> {
        let Some(counter) = counter else {
            return Vec::new();
        };
        let format = PDH_FMT_DOUBLE | PDH_FMT_NOCAP100;
        for _ in 0..3 {
            let mut bytes = (self.buffer.len() * 8) as u32;
            let mut count = 0u32;
            let items = self.buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            let items = if bytes == 0 { std::ptr::null_mut() } else { items };
            // SAFETY: 버퍼와 그 크기를 함께 넘긴다.
            let status = unsafe { PdhGetFormattedCounterArrayW(counter, format, &mut bytes, &mut count, items) };
            if status == PDH_MORE_DATA {
                self.buffer.resize(bytes as usize / 8 + 512, 0);
                continue;
            }
            if status != 0 || items.is_null() {
                return Vec::new();
            }
            // SAFETY: PDH가 `count`개를 채웠고, 이름은 같은 버퍼 안의 0으로 끝나는 문자열이다.
            return unsafe { std::slice::from_raw_parts(items, count as usize) }
                .iter()
                .filter(|i| i.FmtValue.CStatus <= 1)
                .map(|i| unsafe {
                    let len = (0..).take_while(|&n| *i.szName.add(n) != 0).count();
                    let name = String::from_utf16_lossy(std::slice::from_raw_parts(i.szName, len));
                    (name, i.FmtValue.Anonymous.doubleValue)
                })
                .collect();
        }
        Vec::new()
    }
}

/// 인스턴스가 없는 카운터의 값. 읽지 못하면 0이다.
fn value(counter: Option<PDH_HCOUNTER>) -> f64 {
    let Some(counter) = counter else { return 0.0 };
    // SAFETY: 열린 쿼리의 카운터와 결과를 받을 지역 변수를 넘긴다. 성공했을 때만 값을 읽는다.
    unsafe {
        let mut out: PDH_FMT_COUNTERVALUE = std::mem::zeroed();
        let status = PdhGetFormattedCounterValue(counter, PDH_FMT_DOUBLE, std::ptr::null_mut(), &mut out);
        if status == 0 && out.CStatus <= 1 { out.Anonymous.doubleValue.max(0.0) } else { 0.0 }
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: 한 번만 닫는다.
        unsafe { PdhCloseQuery(self.query) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 묶음의_gpu는_가장_바쁜_엔진이다() {
        let gpus = Gpus {
            used: HashMap::from([(1, vec![(0, 30.0), (1, 5.0)]), (2, vec![(0, 20.0)]), (3, vec![(1, 90.0)])]),
            memory: HashMap::from([(1, 100), (2, 50)]),
        };
        assert_eq!(gpus.of([1, 2].into_iter()), (50.0, 150));
        assert_eq!(gpus.of([9].into_iter()), (0.0, 0));
        assert_eq!(instance("pid_12_luid_0x0_phys_0_eng_3"), Some((12, "luid_0x0_phys_0_eng_3")));
        assert_eq!(instance("_Total"), None);
    }
}
