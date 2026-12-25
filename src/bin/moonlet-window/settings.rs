//! 화면 설정. 기록과 같은 폴더의 `window.json`에 둔다.

use anyhow::Result;
use moonlet::store;
use serde::{Deserialize, Serialize};

/// 접힌 창의 모양.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    #[default]
    Normal,
    Wide,
    Tall,
}

impl Shape {
    pub const ALL: [(Shape, &'static str); 3] = [(Shape::Normal, "일반"), (Shape::Wide, "가로"), (Shape::Tall, "세로")];
}

/// 「지금」과 「전체」에서 프로세스를 묶는 방법.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lens {
    /// 작업 관리자처럼 실행 파일로 묶는다.
    #[default]
    Program,
    /// 클로드, 개발 서버, 검사처럼 하는 일로 묶는다.
    Work,
}

impl Lens {
    pub const ALL: [(Lens, &'static str); 2] = [(Lens::Program, "프로그램별"), (Lens::Work, "개발 작업별")];
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Metric {
    Cpu,
    Mem,
    Gpu,
    Disk,
    Net,
}

impl Metric {
    pub const ALL: [Metric; 5] = [Metric::Cpu, Metric::Mem, Metric::Gpu, Metric::Disk, Metric::Net];

    pub fn name(self) -> &'static str {
        match self {
            Metric::Cpu => "CPU",
            Metric::Mem => "메모리",
            Metric::Gpu => "GPU",
            Metric::Disk => "디스크",
            Metric::Net => "네트워크",
        }
    }

    pub fn main(self) -> bool {
        matches!(self, Metric::Cpu | Metric::Mem)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub shape: Shape,
    pub lens: Lens,
    pub show: Vec<Metric>,
    /// 접힌 창 배경의 불투명도(%).
    pub opacity: u8,
    pub topmost: bool,
    /// 접힌 창의 왼쪽, 위, 폭, 높이(화면 픽셀). 크기는 가까운 모서리를 지키며 커지고 줄 때 쓴다.
    pub at: Option<[i32; 4]>,
    /// 펼친 창의 크기(화면 픽셀).
    pub big: Option<[i32; 2]>,
    /// 이 시각까지의 자리 비움은 확인했다.
    pub seen: i64,
    /// 뒤 창으로 클릭을 넘긴다. 다시 켰을 때 누를 수 없으면 곤란하므로 저장하지 않는다.
    #[serde(skip)]
    pub through: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            shape: Shape::Normal,
            lens: Lens::Program,
            show: Metric::ALL.to_vec(),
            opacity: 82,
            topmost: true,
            at: None,
            big: None,
            seen: 0,
            through: false,
        }
    }
}

impl Settings {
    /// 파일이 없거나 깨졌으면 기본값으로 시작한다.
    pub fn load() -> Self {
        let read =
            || -> Result<Self> { Ok(serde_json::from_slice(&std::fs::read(store::folder()?.join("window.json"))?)?) };
        read().unwrap_or_default().checked()
    }

    pub fn save(&self) -> Result<()> {
        let dir = store::folder()?;
        std::fs::create_dir_all(&dir)?;
        // 쓰는 중에 꺼져도 앞의 설정이 남도록 새로 쓴 뒤 바꾼다.
        let new = dir.join("window.json.new");
        std::fs::write(&new, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(new, dir.join("window.json"))?;
        Ok(())
    }

    fn checked(mut self) -> Self {
        self.opacity = self.opacity.clamp(35, 100);
        self.show = self.shown();
        if self.show.is_empty() {
            self.show = Metric::ALL.to_vec();
        }
        self
    }

    /// 고른 항목을 정해진 순서로.
    pub fn shown(&self) -> Vec<Metric> {
        Metric::ALL.into_iter().filter(|m| self.show.contains(m)).collect()
    }

    /// 마지막 하나는 끄지 않는다.
    pub fn toggle(&mut self, m: Metric) {
        if !self.show.contains(&m) {
            self.show.push(m);
        } else if self.show.len() > 1 {
            self.show.retain(|x| *x != m);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 모르는_값과_빠진_값이_있어도_읽는다() {
        let s: Settings = serde_json::from_str(r#"{"shape":"tall","opacity":3,"show":[],"old":1}"#).unwrap();
        let s = s.checked();
        assert_eq!((s.shape, s.opacity, s.show.len(), s.topmost), (Shape::Tall, 35, 5, true));
    }

    #[test]
    fn 마지막_항목은_끄지_않는다() {
        let mut s = Settings { show: vec![Metric::Net, Metric::Cpu], ..Default::default() };
        assert_eq!(s.shown(), [Metric::Cpu, Metric::Net]);
        s.toggle(Metric::Net);
        s.toggle(Metric::Cpu);
        assert_eq!(s.show, [Metric::Cpu]);
    }
}
