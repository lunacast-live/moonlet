//! 키보드와 마우스 입력이 끊긴 시간을 남긴다.

use anyhow::Result;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use crate::store::Store;

/// 이만큼 입력이 없으면 자리를 비운 것으로 본다.
const AWAY_SECS: i64 = 600;

#[derive(Default)]
pub struct Away {
    open: bool,
}

impl Away {
    pub fn step(&mut self, store: &Store, t: i64) -> Result<()> {
        let Some(idle) = idle_secs() else {
            return Ok(());
        };
        if !self.open && idle >= AWAY_SECS {
            store.open_away(t - idle)?;
            self.open = true;
        } else if self.open && idle < AWAY_SECS {
            store.close_away(t - idle)?;
            self.open = false;
        }
        Ok(())
    }
}

/// 마지막 입력 뒤로 지난 시간. 원격 접속으로 움직인 것도 입력이다.
pub fn idle_secs() -> Option<i64> {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: 크기를 채운 구조체를 넘긴다.
    let ok = unsafe { GetLastInputInfo(&mut info) } != 0;
    // 49일마다 0으로 돌아가므로 넘침을 허용하고 뺀다.
    ok.then(|| unsafe { GetTickCount() }.wrapping_sub(info.dwTime) as i64 / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 같은_자리_비움을_두_번_남기지_않는다() {
        let s = Store::init(rusqlite::Connection::open_in_memory().unwrap()).unwrap();
        s.open_away(1000).unwrap();
        s.close_leftovers().unwrap();
        s.open_away(1001).unwrap();
        s.close_away(5000).unwrap();
        assert_eq!(s.away(0).unwrap(), [(1001, Some(5000))]);
        assert!(s.away(6000).unwrap().is_empty());
    }
}
