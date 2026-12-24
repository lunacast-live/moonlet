//! 드라이브에 남은 공간.

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};

/// GetDriveTypeW가 이 PC에 달린 디스크에 돌려주는 값.
const FIXED: u32 = 3;
const GB: f64 = 1_073_741_824.0;
/// 빌드 한 번이나 업데이트로 다 찰 수 있는 크기.
const LOW_GB: f64 = 10.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Drive {
    /// 예: `C:`
    pub name: String,
    pub free: u64,
    pub total: u64,
}

impl Drive {
    pub fn free_gb(&self) -> f64 {
        self.free as f64 / GB
    }

    /// 작은 드라이브는 원래 10GB가 안 남을 수 있어 비율도 함께 본다.
    pub fn low(&self) -> bool {
        self.free_gb() < LOW_GB && (self.free as f64) < self.total as f64 * 0.1
    }
}

/// 네트워크 드라이브와 USB는 읽다가 멈출 수 있어 뺀다.
pub fn drives() -> Vec<Drive> {
    // SAFETY: 받는 값이 없다.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask & (1 << i) != 0).filter_map(|i| read(b'A' + i)).collect()
}

fn read(letter: u8) -> Option<Drive> {
    let root = [u16::from(letter), b':'.into(), b'\\'.into(), 0];
    let (mut free, mut total) = (0, 0);
    // SAFETY: 0으로 끝나는 문자열과 살아 있는 지역 변수를 넘긴다.
    let ok = unsafe {
        GetDriveTypeW(root.as_ptr()) == FIXED
            && GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) != 0
    };
    (ok && total > 0).then(|| Drive { name: format!("{}:", letter as char), free, total })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 남은_공간을_읽고_거의_찼는지_안다() {
        let all = drives();
        assert!(all.iter().any(|d| d.free <= d.total), "{all:?}");
        let drive =
            |free: f64, total: f64| Drive { name: "C:".into(), free: (free * GB) as u64, total: (total * GB) as u64 };
        assert!(drive(5.0, 500.0).low());
        assert!(!drive(20.0, 500.0).low());
        assert!(!drive(5.0, 20.0).low());
    }
}
