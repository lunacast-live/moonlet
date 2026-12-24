//! egui 설정만으로는 안 되는 창 처리와 프로세스 종료.
//!
//! 테두리와 그림자를 없애고 투명을 지키는 방법은 Rigvane(MIT)의 `platform.rs`를 따른다.
//! 저작권 고지는 저장소의 `THIRD-PARTY.md`에 있다.

use std::sync::atomic::{AtomicBool, Ordering};

use moonlet::sample::ProcId;
use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows_sys::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetPriorityClass, GetProcessTimes, NORMAL_PRIORITY_CLASS, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_TERMINATE, SetPriorityClass, TerminateProcess,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass, ShellExecuteW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// 접힌 창인가. 접힌 동안에는 작업 표시줄과 Alt+Tab에 나오지 않는다.
static WIDGET: AtomicBool = AtomicBool::new(true);

#[derive(Clone, Copy)]
pub struct Window(HWND);

/// 왼쪽, 위, 폭, 높이. 화면 픽셀이다.
pub type Bounds = [i32; 4];

impl Window {
    /// 창이 처음 보이기 전에 부른다.
    pub fn prepare(hwnd: isize) -> Self {
        let hwnd = hwnd as HWND;
        // SAFETY: 이 스레드가 만든 창이고, `styles`는 프로그램이 끝날 때까지 남는 함수다.
        unsafe {
            SetWindowSubclass(hwnd, Some(styles), 1, 0);
            SetWindowLongPtrW(hwnd, GWL_STYLE, GetWindowLongPtrW(hwnd, GWL_STYLE));
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, GetWindowLongPtrW(hwnd, GWL_EXSTYLE));
            SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
            let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, keep);
        }
        Self(hwnd)
    }

    pub fn bounds(self) -> Option<Bounds> {
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: 살아 있는 지역 변수를 넘긴다.
        let ok = unsafe { GetWindowRect(self.0, &mut r) } != 0;
        ok.then_some([r.left, r.top, r.right - r.left, r.bottom - r.top])
    }

    /// 위치와 크기를 한 번에 바꿔 깜박이지 않게 한다.
    pub fn place(self, [x, y, w, h]: Bounds) {
        // SAFETY: 우리 창이다.
        unsafe { SetWindowPos(self.0, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) };
    }

    /// 창이 있는 모니터에서 작업 표시줄을 뺀 영역.
    pub fn work_area(self) -> Option<Bounds> {
        // SAFETY: 우리 창이다.
        area(unsafe { MonitorFromWindow(self.0, MONITOR_DEFAULTTONEAREST) })
    }

    pub fn as_widget(self, on: bool) {
        if WIDGET.swap(on, Ordering::Relaxed) == on {
            return;
        }
        // SAFETY: 우리 창이다. 작업 표시줄은 창을 다시 보일 때 이 값을 읽는다.
        unsafe {
            ShowWindow(self.0, SW_HIDE);
            SetWindowLongPtrW(self.0, GWL_EXSTYLE, GetWindowLongPtrW(self.0, GWL_EXSTYLE));
            ShowWindow(self.0, SW_SHOWNA);
        }
    }
}

/// 이 PC에서 열린 포트를 기본 브라우저로 연다.
pub fn browse(port: u16) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (verb, url) = (wide("open"), wide(&format!("http://localhost:{port}/")));
    let none = std::ptr::null;
    // SAFETY: 0으로 끝나는 문자열을 넘기고, 나머지는 비워도 되는 값이다.
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), url.as_ptr(), none(), none(), SW_SHOWNORMAL) };
}

/// 주 모니터의 작업 영역.
pub fn primary_area() -> Option<Bounds> {
    // SAFETY: 값만 넘긴다.
    area(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

/// 그 점에서 가장 가까운 모니터의 작업 영역.
pub fn area_at(x: i32, y: i32) -> Option<Bounds> {
    // SAFETY: 값만 넘긴다.
    area(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

/// 가운데가 어느 화면 안에 있는가. 가장자리에 조금 걸쳐 두는 것은 그대로 둔다.
pub fn on_screen([x, y, w, h]: Bounds) -> bool {
    let (cx, cy) = (x + w / 2, y + h / 2);
    area_at(cx, cy).is_none_or(|[ax, ay, aw, ah]| (ax..ax + aw).contains(&cx) && (ay..ay + ah).contains(&cy))
}

fn area(monitor: HMONITOR) -> Option<Bounds> {
    // SAFETY: 크기를 채운 구조체를 넘긴다.
    unsafe {
        let mut m: MONITORINFO = std::mem::zeroed();
        m.cbSize = size_of::<MONITORINFO>() as u32;
        let ok = GetMonitorInfoW(monitor, &mut m) != 0;
        let r = m.rcWork;
        ok.then_some([r.left, r.top, r.right - r.left, r.bottom - r.top])
    }
}

/// 창을 영역 안으로 옮긴다. 영역보다 크면 줄인다.
pub fn inside([x, y, w, h]: Bounds, [ax, ay, aw, ah]: Bounds) -> Bounds {
    let (w, h) = (w.min(aw), h.min(ah));
    [x.clamp(ax, ax + aw - w), y.clamp(ay, ay + ah - h), w, h]
}

/// 크기를 바꾸되 화면에서 가까운 쪽 모서리를 그대로 둔다. 오른쪽 아래에 둔 창은 왼쪽 위로 커진다.
pub fn resized([x, y, w, h]: Bounds, [nw, nh]: [i32; 2], area: Bounds) -> Bounds {
    let [ax, ay, aw, ah] = area;
    let right = x + w / 2 > ax + aw / 2;
    let bottom = y + h / 2 > ay + ah / 2;
    let x = if right { x + w - nw } else { x };
    let y = if bottom { y + h - nh } else { y };
    inside([x, y, nw, nh], area)
}

/// winit은 창 모양 값이 하나라도 바뀌면 전부 다시 쓴다. 쓸 때마다 우리 값으로 고친다.
unsafe extern "system" fn styles(hwnd: HWND, msg: u32, w: usize, l: isize, _: usize, _: usize) -> isize {
    // 창 전체를 내용으로 쓴다. winit은 그림자를 위해 위쪽 한 줄을 남긴다.
    if msg == WM_NCCALCSIZE && w != 0 {
        return 0;
    }
    // 초점이 바뀔 때 Windows가 제목 표시줄을 그리지 않게 한다.
    let l = if msg == WM_NCACTIVATE { -1 } else { l };
    // SAFETY: Windows가 넘긴 값을 그대로 전한다. WM_STYLECHANGING의 `l`은 STYLESTRUCT다.
    unsafe {
        let result = DefSubclassProc(hwnd, msg, w, l);
        if msg == WM_STYLECHANGING {
            let new = &mut (*(l as *mut STYLESTRUCT)).styleNew;
            if w as i32 == GWL_STYLE {
                *new &= !(WS_CAPTION | WS_SYSMENU | WS_THICKFRAME);
            } else if w as i32 == GWL_EXSTYLE {
                // NVIDIA 드라이버는 이 값이 없으면 투명한 곳을 검게 그릴 수 있다.
                *new |= WS_EX_LAYERED;
                let (on, off) = if WIDGET.load(Ordering::Relaxed) {
                    (WS_EX_TOOLWINDOW, WS_EX_APPWINDOW)
                } else {
                    (WS_EX_APPWINDOW, WS_EX_TOOLWINDOW)
                };
                *new = (*new | on) & !off;
            }
        }
        result
    }
}

/// 끝낸 개수를 돌려준다. PID가 다시 쓰였을 수 있어 생성 시각까지 같은 것만 끝낸다.
pub fn end(ids: &[ProcId]) -> usize {
    // SAFETY: `with`가 살아 있는 핸들을 넘긴다.
    ids.iter().filter(|id| with(id, PROCESS_TERMINATE, |p| unsafe { TerminateProcess(p, 1) != 0 })).count()
}

/// 보통 우선순위의 프로세스를 한 단계 낮추거나, 낮춘 것을 되돌린다. 바꾼 개수를 돌려준다.
/// 프로그램이 스스로 정한 다른 우선순위는 건드리지 않는다. 낮춘 뒤에 켜는 하위 프로세스도 낮게 시작한다.
pub fn slow(ids: &[ProcId], on: bool) -> usize {
    let (from, to) = if on {
        (NORMAL_PRIORITY_CLASS, BELOW_NORMAL_PRIORITY_CLASS)
    } else {
        (BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS)
    };
    // SAFETY: `with`가 살아 있는 핸들을 넘긴다.
    let one = |p: HANDLE| unsafe { GetPriorityClass(p) == from && SetPriorityClass(p, to) != 0 };
    ids.iter().filter(|id| with(id, PROCESS_SET_INFORMATION, one)).count()
}

/// 생성 시각까지 같은 프로세스에만 `act`를 한다.
fn with(id: &ProcId, access: u32, act: impl Fn(HANDLE) -> bool) -> bool {
    // SAFETY: 연 핸들은 이 함수에서 닫고, 결과는 지역 변수로 받는다.
    unsafe {
        let process = OpenProcess(access | PROCESS_QUERY_LIMITED_INFORMATION, 0, id.pid);
        if process.is_null() {
            return false;
        }
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut created, mut a, mut b, mut c) = (zero, zero, zero, zero);
        let known = GetProcessTimes(process, &mut created, &mut a, &mut b, &mut c) != 0;
        let created = i64::from(created.dwHighDateTime) << 32 | i64::from(created.dwLowDateTime);
        let done = known && created == id.created && act(process);
        CloseHandle(process);
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Bounds = [0, 0, 1920, 1040];

    #[test]
    fn 오른쪽_아래에_둔_창은_그_모서리를_지키며_커진다() {
        assert_eq!(resized([1700, 900, 200, 100], [240, 160], SCREEN), [1660, 840, 240, 160]);
        assert_eq!(resized([10, 10, 200, 100], [240, 160], SCREEN), [10, 10, 240, 160]);
    }

    #[test]
    fn 화면_밖으로_나가거나_화면보다_크지_않는다() {
        assert_eq!(inside([5000, -200, 200, 100], SCREEN), [1720, 0, 200, 100]);
        assert_eq!(inside([50, 50, 4000, 3000], SCREEN), [0, 0, 1920, 1040]);
    }

    #[test]
    fn 생성_시각이_다르면_끝내지_않는다() {
        let mut child = std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut sampler = moonlet::sample::Sampler::new();
        sampler.sample().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let found = sampler.sample().unwrap().unwrap();
        let id = found.procs.iter().find(|p| p.id.pid == child.id()).unwrap().id;
        assert_eq!(end(&[ProcId { created: id.created + 1, ..id }]), 0);
        assert!(child.try_wait().unwrap().is_none());
        // 낮추고 되돌린다. 이미 그 상태면 아무것도 하지 않는다.
        assert_eq!([slow(&[id], true), slow(&[id], true)], [1, 0]);
        assert_eq!([slow(&[id], false), slow(&[id], false)], [1, 0]);
        assert_eq!(end(&[id]), 1);
        child.wait().unwrap();
    }
}
