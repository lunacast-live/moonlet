//! 로그인할 때 창 없이 시작하는 수집기. 오류가 나도 기록이 끊기지 않게 다시 시작한다.
#![windows_subsystem = "windows"]

use std::time::Duration;

use moonlet::{record, store};

fn main() {
    loop {
        let Err(e) = record::run() else { return };
        if e.is::<record::AlreadyRunning>() {
            return;
        }
        store::log("recorder.log", &format!("{e:#}"));
        std::thread::sleep(Duration::from_secs(10));
    }
}
