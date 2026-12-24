//! 화면에서 한 덩어리로 보이는 단위. 기록의 묶음(`Key`)보다 크다.

use moonlet::bank;
use moonlet::group::{DOCKER_SELF, Key, Kind, Usage};
use moonlet::store::{Event, What};

use crate::feed::Row;
use crate::icon::Icon;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Unit {
    /// worktree나 저장소. 그 안에서 도는 서버와 클로드 세션이 모두 들어간다.
    Place(String),
    /// 저장소 밖에서 도는, 이름이 있는 개발 프로그램.
    Project(String),
    /// 어디 것인지 모르는 개발 작업.
    Loose,
    Claude,
    Docker,
    Windows,
    /// Windows 가운데 원인을 알려면 따로 봐야 하는 것.
    System(String),
    Bank,
    App(String),
    /// PC 전체에 대한 일.
    Pc,
    Drive(String),
}

/// Windows의 여러 부분 가운데 나눠 봐도 할 수 있는 일이 없는 것.
const CORE: [&str; 5] = ["Windows", "Windows 커널", "화면 합성(dwm)", "탐색기", "압축된 메모리"];

impl Unit {
    pub fn of(key: &Key) -> Unit {
        match key.kind {
            Kind::Docker => Unit::Docker,
            Kind::Dev | Kind::Agent if !key.place.is_empty() => Unit::Place(key.place.clone()),
            Kind::Agent => Unit::Claude,
            // 작업 이름 앞에 프로젝트 이름이 붙어 있으면 그것으로 묶는다.
            Kind::Dev => match key.name.split_once(' ') {
                Some((name, task)) if task.starts_with("Python") || task.starts_with("Node") => {
                    Unit::Project(name.into())
                }
                _ => Unit::Loose,
            },
            Kind::App if key.place == bank::PLACE => Unit::Bank,
            Kind::App if key.name == "claude" => Unit::Claude,
            Kind::App => Unit::App(key.name.clone()),
            Kind::System if key.name == DOCKER_SELF => Unit::Docker,
            Kind::System if CORE.contains(&key.name.as_str()) => Unit::Windows,
            Kind::System => Unit::System(key.name.clone()),
        }
    }

    pub fn of_event(e: &Event) -> Unit {
        match &e.item {
            Some(key) => Unit::of(key),
            None if e.what == What::Space => Unit::Drive(e.who.clone().unwrap_or_default()),
            None => Unit::Pc,
        }
    }

    pub fn name(&self) -> String {
        match self {
            Unit::Place(p) => short(p).to_owned(),
            Unit::Project(n) | Unit::System(n) => n.clone(),
            Unit::App(n) => friendly(n).to_owned(),
            Unit::Loose => "그 밖의 개발 작업".into(),
            Unit::Claude => "클로드".into(),
            Unit::Docker => "도커".into(),
            Unit::Windows => "Windows".into(),
            Unit::Bank => bank::PLACE.into(),
            Unit::Pc => "PC 전체".into(),
            Unit::Drive(d) => format!("{d} 드라이브"),
        }
    }

    pub fn icon(&self) -> Icon {
        match self {
            Unit::Place(_) => Icon::Branch,
            Unit::Project(_) | Unit::Loose => Icon::Prompt,
            Unit::Claude => Icon::Star,
            Unit::Docker => Icon::Ship,
            Unit::Windows => Icon::Windows,
            Unit::System(n) if n.contains("보안") => Icon::Shield,
            Unit::System(_) => Icon::Windows,
            Unit::Bank => Icon::Bank,
            Unit::App(n) if browser(n) => Icon::Globe,
            Unit::App(_) => Icon::App,
            Unit::Pc => Icon::Pc,
            Unit::Drive(_) => Icon::Disk,
        }
    }
}

/// 묶음 하나의 그림.
pub fn icon(key: &Key) -> Icon {
    match key.kind {
        Kind::Dev => Icon::Prompt,
        Kind::Agent => Icon::Star,
        _ => Unit::of(key).icon(),
    }
}

/// 목록에 보일 묶음의 이름.
pub fn label(key: &Key) -> &str {
    if key.kind == Kind::App { friendly(&key.name) } else { &key.name }
}

/// 저장소 이름과, 도구가 겹치지 않게 뒤에 붙인 여섯 글자를 뺀다.
pub fn short(place: &str) -> &str {
    let last = place.rsplit('/').next().unwrap_or(place);
    match last.rsplit_once('-') {
        Some((name, tail)) if !name.is_empty() && tail.len() == 6 && tail.bytes().all(|b| b.is_ascii_hexdigit()) => {
            name
        }
        _ => last,
    }
}

fn browser(name: &str) -> bool {
    ["chrome", "msedge", "firefox", "whale", "brave"].contains(&name)
}

fn friendly(name: &str) -> &str {
    match name {
        "chrome" => "크롬",
        "msedge" => "엣지",
        "firefox" => "파이어폭스",
        "whale" => "웨일",
        "claude" => "클로드",
        _ => name,
    }
}

/// 한 단위에 든 묶음들과 합계.
pub struct Group<'a> {
    pub unit: Unit,
    pub sum: Usage,
    pub rows: Vec<&'a Row>,
}

pub fn groups(rows: &[Row]) -> Vec<Group<'_>> {
    let mut out: Vec<Group<'_>> = Vec::new();
    let mut at = std::collections::HashMap::new();
    for r in rows {
        let unit = Unit::of(&r.usage.key);
        let i = *at.entry(unit.clone()).or_insert_with(|| {
            out.push(Group { unit, sum: Usage::default(), rows: Vec::new() });
            out.len() - 1
        });
        let (g, u) = (&mut out[i], &r.usage);
        g.sum.cpu += u.cpu;
        g.sum.mem += u.mem;
        g.sum.io += u.io;
        g.sum.net += u.net;
        g.sum.procs += u.procs;
        // 엔진마다 따로 세지 못하므로 가장 바쁜 것의 값을 쓴다.
        g.sum.gpu = g.sum.gpu.max(u.gpu);
        g.sum.vram += u.vram;
        g.rows.push(r);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 기록의_묶음을_알아보는_단위로_모은다() {
        let of = |kind, place: &str, name: &str| {
            let u = Unit::of(&Key { kind, place: place.into(), name: name.into() });
            u.name()
        };
        assert_eq!(of(Kind::Dev, "shop/fix-cart-0a1b2c", "api"), "fix-cart");
        assert_eq!(of(Kind::Agent, "shop/fix-cart-0a1b2c", "클로드 세션"), "fix-cart");
        assert_eq!(of(Kind::Agent, "", "클로드 세션"), "클로드");
        assert_eq!(of(Kind::App, "", "claude"), "클로드");
        assert_eq!(of(Kind::Dev, "", "Painter Python main.py"), "Painter");
        assert_eq!(of(Kind::Dev, "", "Python main.py"), "그 밖의 개발 작업");
        assert_eq!(of(Kind::System, "", "화면 합성(dwm)"), "Windows");
        assert_eq!(of(Kind::System, "", "Windows 보안 검사"), "Windows 보안 검사");
        assert_eq!(of(Kind::System, "", DOCKER_SELF), of(Kind::Docker, "shop", "redis"));
        assert_eq!(of(Kind::App, bank::PLACE, "IPinside"), bank::PLACE);
        // 여섯 글자라도 16진수가 아니면 이름의 일부다.
        assert_eq!(short("shop/new-search"), "new-search");
    }
}
