//! GPU, 디스크, 네트워크의 전체 값을 Windows 성능 카운터로 읽는다.

use std::collections::HashMap;

use anyhow::{Result, bail};
use windows_sys::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW,
    PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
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
}

pub struct Counters {
    query: PDH_HQUERY,
    gpu: Option<PDH_HCOUNTER>,
    disk: Option<PDH_HCOUNTER>,
    net: Option<PDH_HCOUNTER>,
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
            disk: add(r"\PhysicalDisk(*)\% Idle Time"),
            net: add(r"\Network Interface(*)\Bytes Total/sec"),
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
        let mut engines: HashMap<String, f64> = HashMap::new();
        for (name, v) in self.values(self.gpu) {
            let engine = name.split_once("_luid_").map_or(name.as_str(), |(_, e)| e);
            *engines.entry(engine.to_owned()).or_default() += v;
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

impl Drop for Counters {
    fn drop(&mut self) {
        // SAFETY: 한 번만 닫는다.
        unsafe { PdhCloseQuery(self.query) };
    }
}
