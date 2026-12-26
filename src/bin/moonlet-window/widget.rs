//! 접힌 창. 일반, 가로, 세로 세 모양이 있다.

use eframe::egui::{
    Color32, CursorIcon, Painter, Rect, Response, Role, Sense, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use moonlet::ask;
use moonlet::store::{Event, What, mb};

use crate::feed::{Data, Frame, Point, hour, mem_pct};
use crate::settings::{Metric, Settings, Shape};
use crate::theme::*;
use crate::unit::Unit;

/// 새 값이 이만큼 안 오면 멈춘 것으로 보여 준다.
const STALE_SECS: u64 = 10;
const MAX_WHY: usize = 2;

/// 보여 줄 내용. 크기를 재는 쪽과 그리는 쪽이 같은 것을 본다.
struct Look {
    values: Vec<(Metric, String)>,
    why: Vec<Why>,
    notes: Vec<String>,
    hour: Vec<Point>,
    stale: bool,
}

/// 접힌 창에서 알린 것을 누르면 열 곳.
#[derive(Clone, PartialEq, Debug)]
pub enum Go {
    /// 그 일의 기록.
    Event(Unit),
    /// 자리 비운 동안의 일.
    Away,
}

/// 지금 평소와 다른 것.
struct Why {
    unit: Unit,
    name: String,
    /// 어느 worktree나 저장소인가. 없으면 비어 있다.
    place: String,
    now: String,
    usual: String,
}

impl Why {
    fn height(&self) -> f32 {
        if self.place.is_empty() { 44.0 } else { 62.0 }
    }
}

impl Look {
    fn new(data: &Data, s: &Settings) -> Self {
        let frame = data.now.as_ref().map(|(_, _, f)| f.as_ref());
        let stale = data.now.as_ref().is_some_and(|(at, _, _)| at.elapsed().as_secs() > STALE_SECS);
        let shown = s.shown().into_iter();
        let values = shown.map(|m| (m, frame.map_or_else(|| "–".into(), |f| value(m, f)))).collect();

        let open: Vec<&Event> = data.past.events.iter().filter(|e| e.end.is_none()).collect();
        let why = open.iter().take(MAX_WHY).map(|e| reason(e, frame)).collect();
        let mut notes = Vec::new();
        if open.len() > MAX_WHY {
            notes.push(format!("그 밖에 {}건", open.len() - MAX_WHY));
        }
        if let Some(n) = data.past.unseen.as_ref().map(|a| a.count).filter(|n| *n > 0) {
            notes.push(format!("자리 비운 동안 {n}건"));
        }
        if stale {
            notes.push("멈춤".into());
        }
        Self { values, why, notes, hour: hour(data).into(), stale }
    }

    fn ink(&self) -> Color32 {
        if self.stale { DIM } else { INK }
    }
}

pub fn value(m: Metric, f: &Frame) -> String {
    match m {
        Metric::Cpu => format!("{:.0}%", f.totals.cpu),
        Metric::Mem => format!("{:.0}%", mem_pct(&f.totals)),
        Metric::Gpu => format!("{:.0}%", f.rates.gpu),
        Metric::Disk => format!("{:.0}%", f.rates.disk),
        Metric::Net => format!("{}/s", ask::size(f.rates.net)),
    }
}

fn reason(e: &Event, frame: Option<&Frame>) -> Why {
    let row = frame.and_then(|f| f.rows.iter().find(|r| Some(&r.usage.key) == e.item.as_ref()));
    if e.what == What::Space {
        return Why {
            unit: Unit::of_event(e),
            name: format!("{} 드라이브", e.who.as_deref().unwrap_or("어느")),
            place: String::new(),
            now: format!("{:.1}GB", e.peak),
            usual: "남은 공간이 거의 없음".into(),
        };
    }
    let (name, place) =
        e.item.as_ref().map_or_else(|| ("PC 전체".into(), String::new()), |k| (k.name.clone(), k.place.clone()));
    let rate = |v: f64| format!("{}/s", ask::size(v));
    // 막 끝난 작업이면 지금 값이 없으므로 기록된 최고값을 쓴다.
    let now = |f: fn(&moonlet::group::Usage) -> f64| row.map_or(e.peak, |r| f(&r.usage));
    let (value, show): (f64, fn(f64) -> String) = match e.what {
        What::Cpu => (now(|u| u.cpu), ask::pct),
        What::Memory | What::Growing => (now(|u| mb(u.mem)), ask::gb),
        What::Net => (now(|u| u.net), |v| format!("{}/s", ask::size(v))),
        What::Io => (now(|u| u.io), |v| format!("{}/s", ask::size(v))),
        What::PcCpu => (frame.map_or(e.peak, |f| f.totals.cpu), ask::pct),
        What::PcMemory => (frame.map_or(e.peak, |f| mem_pct(&f.totals)), ask::pct),
        What::Restarted => (e.peak, |v| format!("{v:.0}번")),
        What::Relaunched => (e.peak, |v| format!("1분 {v:.0}번")),
        What::Space => (e.peak, |v| format!("{v:.1}GB")),
    };
    let label = match e.what {
        What::Cpu | What::PcCpu => "CPU",
        What::Memory | What::PcMemory => "메모리",
        What::Growing => "메모리",
        What::Net => "네트워크",
        What::Io => "디스크",
        What::Restarted => "다시 시작",
        What::Relaunched => "계속 꺼졌다 켜짐",
        What::Space => "남은 공간",
    };
    let usual = match (e.what, e.usual_hi) {
        (What::Relaunched, _) => label.to_owned(),
        (What::Growing, _) => format!("{label}, {}에서 계속 늘어남", ask::gb(e.first)),
        (What::Net | What::Io, Some(h)) => format!("{label}, 평소 {} 이하", rate(h)),
        (_, Some(h)) => format!("{label}, 평소 {} 이하", show(h)),
        _ => format!("{label} 사용량이 높음"),
    };
    Why { unit: Unit::of_event(e), name, place, now: show(value), usual }
}

pub fn size(p: &Painter, data: &Data, s: &Settings) -> Vec2 {
    let look = Look::new(data, s);
    let n = look.values.len() as f32;
    let notes = look.notes.len() as f32;
    match s.shape {
        Shape::Normal => {
            let why = if look.why.is_empty() { 0.0 } else { 10.0 + look.why.iter().map(Why::height).sum::<f32>() };
            let tail = if notes == 0.0 { 0.0 } else { 6.0 + notes * 22.0 };
            vec2(236.0, 16.0 + n * 34.0 + why + tail)
        }
        Shape::Tall => vec2(96.0, 16.0 + n * 46.0 + tall_notes(&look).len() as f32 * 18.0),
        Shape::Wide => {
            let cells: f32 = look.values.iter().map(|(m, _)| wide_cell(p, *m)).sum();
            let notes: f32 = wide_notes(&look).iter().map(|t| wide(p, t, &font(13.0, Medium)) + 20.0).sum();
            vec2((cells + notes + 12.0).ceil(), 44.0)
        }
    }
}

/// 누르면 펼치고, 끌면 옮긴다. 알린 것을 눌렀으면 그것을 볼 곳도 돌려준다.
pub fn ui(ui: &mut Ui, data: &Data, s: &Settings) -> (Response, Option<Go>) {
    let look = Look::new(data, s);
    let rect = ui.max_rect();
    let r = ui.interact(rect, ui.scope_id().with("widget"), Sense::click_and_drag());
    let spoken = look.values.iter().map(|(m, v)| format!("{} {v}", m.name())).collect::<Vec<_>>().join(", ");
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("크게 펼치기. {spoken}")));
    let p = ui.painter();
    let alpha = (f32::from(s.opacity) / 100.0 * 255.0).round() as u8;
    p.rect_filled(rect, 14.0, Color32::from_rgba_unmultiplied(BACK.r(), BACK.g(), BACK.b(), alpha));
    let mut hits = Hits { ui, all: r, go: None };
    match s.shape {
        Shape::Normal => normal(p, rect, &look, &mut hits),
        Shape::Tall => tall(p, rect, &look, &mut hits),
        Shape::Wide => across(p, rect, &look, &mut hits),
    }
    (hits.all, hits.go)
}

/// 알린 것마다 누를 수 있는 자리. 그 위에서 끌어도 창이 옮겨진다.
struct Hits<'a> {
    ui: &'a Ui,
    all: Response,
    go: Option<Go>,
}

impl Hits<'_> {
    /// 글자를 쓰기 전에 부른다.
    fn add(&mut self, rect: Rect, name: &str, go: Go) {
        let r = self.ui.interact(rect, self.ui.scope_id().with(("go", name)), Sense::click_and_drag());
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name} 기록 보기")));
        let r = r.on_hover_cursor(CursorIcon::PointingHand);
        if r.hovered() || r.has_focus() {
            self.ui.painter().rect_filled(rect, 8.0, BAND);
        }
        if r.clicked() {
            self.go = Some(go);
        }
        self.all = self.all.union(r);
    }

    fn note(&mut self, rect: Rect, note: &str) {
        if note.contains("비운 동안") {
            self.add(rect, note, Go::Away);
        }
    }
}

fn normal(p: &Painter, rect: Rect, look: &Look, hits: &mut Hits<'_>) {
    let (l, r) = (rect.left() + 16.0, rect.right() - 16.0);
    let mut y = rect.top() + 8.0;
    for (m, v) in &look.values {
        let mid = y + 17.0;
        text(p, pos2(l, mid), Side::Left, m.name(), font(13.0, Medium), DIM);
        num(p, pos2(r, mid), Side::Right, v, font(if m.main() { 20.0 } else { 16.0 }, Bold), look.ink());
        if m.main() {
            spark(p, Rect::from_min_max(pos2(l + 58.0, mid - 9.0), pos2(r - 62.0, mid + 9.0)), *m, look);
        }
        y += 34.0;
    }
    if !look.why.is_empty() {
        y += 5.0;
        p.hline(l..=r, y, Stroke::new(1.0, LINE));
        y += 5.0;
        for w in &look.why {
            let row = Rect::from_x_y_ranges(l - 8.0..=r + 8.0, y..=y + w.height() - 2.0);
            hits.add(row, &format!("{} {} {}", w.name, w.place, w.usual), Go::Event(w.unit.clone()));
            let used = num(p, pos2(r, y + 13.0), Side::Right, &w.now, font(14.0, Bold), HOT);
            fit(p, pos2(l, y + 13.0), Side::Left, &w.name, font(14.0, Medium), INK, r - l - used - 8.0);
            fit(p, pos2(l, y + 31.0), Side::Left, &w.usual, font(13.0, Regular), DIM, r - l);
            fit(p, pos2(l, y + 49.0), Side::Left, &w.place, font(13.0, Regular), DIM, r - l);
            y += w.height();
        }
    }
    if !look.notes.is_empty() {
        y += 3.0;
        for n in &look.notes {
            hits.note(Rect::from_x_y_ranges(l - 8.0..=r + 8.0, y..=y + 22.0), n);
            fit(p, pos2(l, y + 11.0), Side::Left, n, font(13.0, Medium), INK, r - l);
            y += 22.0;
        }
    }
}

fn tall_notes(look: &Look) -> Vec<String> {
    let mut out = Vec::new();
    if !look.why.is_empty() {
        out.push("평소와 다름".to_owned());
    }
    out.extend(look.notes.iter().filter(|n| !n.starts_with("그 밖")).map(|n| n.replace("자리 비운 동안", "비운 동안")));
    out
}

fn tall(p: &Painter, rect: Rect, look: &Look, hits: &mut Hits<'_>) {
    let x = rect.center().x;
    let mut y = rect.top() + 8.0;
    for (m, v) in &look.values {
        text(p, pos2(x, y + 13.0), Side::Center, m.name(), font(13.0, Medium), DIM);
        num(p, pos2(x, y + 32.0), Side::Center, v, font(if m.main() { 20.0 } else { 15.0 }, Bold), look.ink());
        y += 46.0;
    }
    for n in tall_notes(look) {
        let color = if n == "평소와 다름" { HOT } else { INK };
        let row = Rect::from_x_y_ranges(rect.left() + 4.0..=rect.right() - 4.0, y - 1.0..=y + 17.0);
        match look.why.as_slice() {
            // 여럿이면 「지금」 탭에서 고른다.
            [w] if n == "평소와 다름" => hits.add(row, &n, Go::Event(w.unit.clone())),
            _ => hits.note(row, &n),
        }
        fit(p, pos2(x, y + 8.0), Side::Center, &n, font(12.0, Medium), color, rect.width() - 8.0);
        y += 18.0;
    }
}

const SPARK: f32 = 54.0;

fn wide_value(p: &Painter, m: Metric) -> f32 {
    let longest = if m == Metric::Net { "999.9MB/s" } else { "100%" };
    num_width(p, longest, &font(if m == Metric::Net { 16.0 } else { 20.0 }, Bold))
}

fn wide_cell(p: &Painter, m: Metric) -> f32 {
    let spark = if m.main() { SPARK + 9.0 } else { 0.0 };
    24.0 + wide(p, m.name(), &font(13.0, Medium)) + 9.0 + wide_value(p, m) + spark
}

fn wide_notes(look: &Look) -> Vec<String> {
    let why = look.why.iter().map(|w| format!("{} {}", short(&w.name), w.now));
    why.chain(look.notes.iter().cloned()).collect()
}

/// 가로 막대가 화면을 넘지 않게 긴 이름을 줄인다.
fn short(name: &str) -> String {
    const MAX: usize = 24;
    if name.chars().count() <= MAX { name.to_owned() } else { name.chars().take(MAX - 1).collect::<String>() + "…" }
}

fn across(p: &Painter, rect: Rect, look: &Look, hits: &mut Hits<'_>) {
    let y = rect.center().y;
    let mut x = rect.left() + 6.0;
    for (m, v) in &look.values {
        let mut at = x + 12.0;
        at += text(p, pos2(at, y), Side::Left, m.name(), font(13.0, Medium), DIM) + 9.0;
        let w = wide_value(p, *m);
        let f = font(if *m == Metric::Net { 16.0 } else { 20.0 }, Bold);
        num(p, pos2(at, y), Side::Left, v, f, look.ink());
        if m.main() {
            let from = pos2(at + w + 9.0, y - 11.0);
            spark(p, Rect::from_min_size(from, vec2(SPARK, 22.0)), *m, look);
        }
        x += wide_cell(p, *m);
    }
    for (i, n) in wide_notes(look).iter().enumerate() {
        let color = if i < look.why.len() { HOT } else { INK };
        let row = Rect::from_min_size(
            pos2(x + 3.0, rect.top() + 6.0),
            vec2(wide(p, n, &font(13.0, Medium)) + 14.0, rect.height() - 12.0),
        );
        match look.why.get(i) {
            Some(w) => hits.add(row, n, Go::Event(w.unit.clone())),
            None => hits.note(row, n),
        }
        x += text(p, pos2(x + 10.0, y), Side::Left, n, font(13.0, Medium), color) + 20.0;
    }
}

fn spark(p: &Painter, rect: Rect, m: Metric, look: &Look) {
    let (by, color): (fn(&Point) -> f64, _) = if m == Metric::Cpu { (|q| q.cpu, INK) } else { (|q| q.mem, MEM) };
    let Some(end) = look.hour.last().map(|q| q.t) else {
        return;
    };
    curve(p, rect, &look.hour, (end - 3600, end), 100.0, by, Stroke::new(1.6, color));
}
