//! 로그인할 때 창 없이 시작하는 수집기. 오류가 나도 기록이 끊기지 않게 다시 시작한다.
#![windows_subsystem = "windows"]

use std::io::Write;
use std::time::Duration;

use moonlet::{record, store};

fn main() {
    loop {
        let Err(e) = record::run() else { return };
        if e.is::<record::AlreadyRunning>() {
            return;
        }
        log(&format!("{e:#}"));
        std::thread::sleep(Duration::from_secs(10));
    }
}

/// 볼 창이 없으므로 파일에 남긴다. 계속 실패해도 파일이 끝없이 커지지 않게 한다.
fn log(message: &str) {
    let Ok(path) = store::folder().map(|d| d.join("recorder.log")) else { return };
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 1_000_000);
    let file = std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(path);
    if let Ok(mut f) = file {
        let _ = writeln!(f, "{} {message}", jiff::Timestamp::now());
    }
}
