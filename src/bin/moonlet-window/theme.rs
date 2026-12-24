//! 색, 글꼴, 그리기 도우미.

use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2, Rect, Response, Role, Sense, Shape,
    Stroke, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use crate::feed::Point;

pub const BACK: Color32 = Color32::from_rgb(21, 23, 26);
pub const INK: Color32 = Color32::from_rgb(244, 245, 246);
pub const DIM: Color32 = Color32::from_rgb(163, 170, 179);
pub const MEM: Color32 = Color32::from_rgb(143, 184, 255);
/// 평소와 다른 것에만 쓴다.
pub const HOT: Color32 = Color32::from_rgb(255, 127, 107);
pub const LINE: Color32 = Color32::from_rgb(49, 51, 54);
/// 구역 배경.
pub const SOFT: Color32 = Color32::from_rgb(37, 39, 42);
/// 평소 범위.
pub const BAND: Color32 = Color32::from_rgb(66, 68, 72);
/// 막대의 빈 부분과 그래프 바닥.
pub const DEEP: Color32 = Color32::from_rgb(15, 16, 18);
/// 클로드 세션이 쓰는 메모리. 서버가 쓰는 것과 나눠 보인다.
pub const AGENT: Color32 = Color32::from_rgb(93, 127, 184);
/// 밝은 바탕 위의 글자.
pub const DARK: Color32 = BACK;

/// 칸 사이.
pub const GAP: f32 = 12.0;

#[derive(Clone, Copy)]
pub enum Weight {
    Regular,
    Medium,
    Bold,
}
pub use Weight::{Bold, Medium, Regular};

pub fn font(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Regular => FontFamily::Proportional,
        Medium => FontFamily::Name("medium".into()),
        Bold => FontFamily::Name("bold".into()),
    };
    FontId::new(size, family)
}

/// Pretendard가 설치돼 있으면 쓰고, 없으면 Windows의 맑은 고딕을 쓴다.
pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let backup = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let wanted = [
        (FontFamily::Proportional, "Pretendard-Regular.otf", "malgun.ttf"),
        (FontFamily::Name("medium".into()), "Pretendard-Medium.otf", "malgun.ttf"),
        (FontFamily::Name("bold".into()), "Pretendard-SemiBold.otf", "malgunbd.ttf"),
    ];
    for (family, first, second) in wanted {
        let mut list = backup.clone();
        if let Some((name, data)) = [first, second].into_iter().find_map(|f| Some((f, load(f)?))) {
            fonts.font_data.insert(name.to_owned(), Arc::new(data));
            list.insert(0, name.to_owned());
        }
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = Vec2::ZERO;
        s.visuals.panel_fill = BACK;
        s.visuals.override_text_color = Some(INK);
        s.interaction.selectable_labels = false;
    });
}

/// 글꼴 파일은 수 MB라 메모리에 복사하지 않고 파일을 그대로 연결한다.
fn load(file: &str) -> Option<FontData> {
    let user = std::env::var_os("LOCALAPPDATA").map(|d| std::path::PathBuf::from(d).join(r"Microsoft\Windows\Fonts"));
    let windows = std::env::var_os("WINDIR").map(|d| std::path::PathBuf::from(d).join("Fonts"));
    let path = [user, windows].into_iter().flatten().map(|d| d.join(file)).find(|p| p.is_file())?;
    let file = std::fs::File::open(path).ok()?;
    // SAFETY: 설치된 글꼴 파일은 쓰는 동안 Windows가 고치지 못하게 막는다.
    let map = unsafe { memmap2::Mmap::map(&file) }.ok()?;
    Some(FontData::from_blob(Arc::new(map), 0))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Left,
    Center,
    Right,
}

/// 세로로 `at.y`에 가운데를 맞춘다. 폭을 돌려준다.
pub fn text(p: &Painter, at: Pos2, side: Side, s: &str, font: FontId, color: Color32) -> f32 {
    fit(p, at, side, s, font, color, f32::INFINITY)
}

/// `max`보다 길면 끝을 줄인다.
pub fn fit(p: &Painter, at: Pos2, side: Side, s: &str, font: FontId, color: Color32, max: f32) -> f32 {
    let mut job = LayoutJob::single_section(s.to_owned(), TextFormat::simple(font, color));
    job.wrap.max_width = max;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = p.layout_job(job);
    let size = galley.size();
    p.galley(pos2(left(at.x, side, size.x), at.y - size.y / 2.0), galley, color);
    size.x
}

fn left(x: f32, side: Side, width: f32) -> f32 {
    match side {
        Side::Left => x,
        Side::Center => x - width / 2.0,
        Side::Right => x - width,
    }
}

/// 숫자마다 같은 폭을 줘서 값이 바뀌어도 흔들리지 않게 그린다.
pub fn num(p: &Painter, at: Pos2, side: Side, s: &str, font: FontId, color: Color32) -> f32 {
    let cell = digit(p, &font);
    let width = num_width(p, s, &font);
    let mut x = left(at.x, side, width);
    for (is_digit, part) in parts(s) {
        if is_digit {
            text(p, pos2(x + cell / 2.0, at.y), Side::Center, part, font.clone(), color);
            x += cell;
        } else {
            x += text(p, pos2(x, at.y), Side::Left, part, font.clone(), color);
        }
    }
    width
}

pub fn num_width(p: &Painter, s: &str, font: &FontId) -> f32 {
    let cell = digit(p, font);
    parts(s).map(|(d, part)| if d { cell } else { wide(p, part, font) }).sum()
}

pub fn wide(p: &Painter, s: &str, font: &FontId) -> f32 {
    p.layout_no_wrap(s.to_owned(), font.clone(), INK).size().x
}

fn digit(p: &Painter, font: &FontId) -> f32 {
    p.fonts_mut(|f| ('0'..='9').map(|c| f.glyph_width(font, c)).fold(0.0, f32::max))
}

/// 숫자는 한 글자씩, 나머지는 이어진 덩어리로 자른다.
fn parts(s: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut rest = s;
    std::iter::from_fn(move || {
        let first = rest.chars().next()?;
        let is_digit = first.is_ascii_digit();
        let len = if is_digit { 1 } else { rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len()) };
        let (part, tail) = rest.split_at(len);
        rest = tail;
        Some((is_digit, part))
    })
}

/// 기록이 빈 곳은 잇지 않는다. `max`는 세로축의 끝 값이다.
pub fn curve(
    p: &Painter, rect: Rect, points: &[Point], span: (i64, i64), max: f64, by: fn(&Point) -> f64, stroke: Stroke,
) {
    let (from, to) = span;
    let (from, len) = (from as f64, (to - from).max(1) as f64);
    let gap = gap(points);
    let place = |q: &Point| {
        let x = rect.left() + ((q.t as f64 - from) / len).clamp(0.0, 1.0) as f32 * rect.width();
        let y = rect.bottom() - 1.0 - (by(q) / max).clamp(0.0, 1.0) as f32 * (rect.height() - 2.0);
        pos2(x, y)
    };
    for run in points.chunk_by(|a, b| b.t - a.t <= gap) {
        let line: Vec<Pos2> = run.iter().map(place).collect();
        match line[..] {
            [one] => drop(p.circle_filled(one, stroke.width, stroke.color)),
            _ => drop(p.add(Shape::line(line, stroke))),
        }
    }
}

/// 점 사이가 이보다 벌어지면 기록이 없는 것이다.
pub fn gap(points: &[Point]) -> i64 {
    let step = points.windows(2).map(|w| w[1].t - w[0].t).filter(|d| *d >= 60).min().unwrap_or(60);
    (step * 2).max(180)
}

/// 글자만 있는 단추. 고른 것은 배경을 칠한다.
pub fn chip(ui: &mut Ui, label: &str, on: bool) -> Response {
    let f = font(14.0, Medium);
    let width = wide(ui.painter(), label, &f) + 22.0;
    let (rect, r) = ui.allocate_exact_size(vec2(width, 32.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
    if on || r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 9.0, if on { BAND } else { SOFT });
    }
    let color = if on || r.hovered() { INK } else { DIM };
    text(ui.painter(), rect.center(), Side::Center, label, f, color);
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 여러 줄로 접히는 글. `rows`줄을 넘으면 끝을 줄인다. 왼쪽 위에서 시작하고 높이를 돌려준다.
pub fn wrap(p: &Painter, at: Pos2, s: &str, font: FontId, color: Color32, width: f32, rows: usize) -> f32 {
    let mut job = LayoutJob::single_section(s.to_owned(), TextFormat::simple(font, color));
    job.wrap.max_width = width;
    job.wrap.max_rows = rows;
    let galley = p.layout_job(job);
    let height = galley.size().y;
    p.galley(at, galley, color);
    height
}

/// 얼마나 찼는지 보이는 막대. `part`는 0에서 1 사이다.
pub fn gauge(p: &Painter, rect: Rect, part: f64, color: Color32) {
    let round = rect.height() / 2.0;
    p.rect_filled(rect, round, DEEP);
    let width = (part.clamp(0.0, 1.0) as f32 * rect.width()).max(rect.height());
    p.rect_filled(rect.with_max_x(rect.left() + width), round, color);
}

/// 폭을 똑같이 나눈 칸.
pub fn cells(rect: Rect, n: usize) -> impl Iterator<Item = Rect> {
    let w = (rect.width() - GAP * (n.max(1) - 1) as f32) / n.max(1) as f32;
    (0..n)
        .map(move |i| Rect::from_min_size(pos2(rect.left() + (w + GAP) * i as f32, rect.top()), vec2(w, rect.height())))
}

/// 이어 붙인 단추 가운데 하나를 고른다. 차지한 폭을 돌려준다.
pub fn choose<T: Copy + PartialEq>(ui: &mut Ui, at: Pos2, height: f32, all: &[(T, &str)], now: &mut T) {
    let f = font(14.0, Medium);
    let widths: Vec<f32> = all.iter().map(|(_, s)| wide(ui.painter(), s, &f) + 28.0).collect();
    let whole = Rect::from_min_size(at, vec2(choose_width(ui, all), height));
    ui.painter().rect_filled(whole, 10.0, SOFT);
    let mut x = at.x + 3.0;
    for ((value, name), w) in all.iter().zip(widths) {
        let rect = Rect::from_min_size(pos2(x, at.y + 3.0), vec2(w, height - 6.0));
        let r = press(ui, rect, name);
        let on = *value == *now;
        if on {
            ui.painter().rect_filled(rect, 8.0, BAND);
        }
        text(ui.painter(), rect.center(), Side::Center, name, f.clone(), if on || r.hovered() { INK } else { DIM });
        if r.clicked() {
            *now = *value;
        }
        x += w;
    }
}

/// `choose`가 차지할 폭.
pub fn choose_width<T>(ui: &Ui, all: &[(T, &str)]) -> f32 {
    all.iter().map(|(_, s)| wide(ui.painter(), s, &font(14.0, Medium)) + 28.0).sum::<f32>() + 6.0
}

/// 이미 자리를 정한 곳을 누를 수 있게 한다. `name`은 화면을 읽어 주는 프로그램과 시험이 쓴다.
pub fn press(ui: &Ui, rect: Rect, name: &str) -> Response {
    let r = ui.interact(rect, ui.scope_id().with(("press", name)), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 배경이 있는 단추.
pub fn button(ui: &Ui, rect: Rect, name: &str, label: &str, back: Color32, ink: Color32) -> Response {
    let r = press(ui, rect, name);
    let back = if r.hovered() || r.has_focus() { back.lerp_to_gamma(INK, 0.15) } else { back };
    ui.painter().rect_filled(rect, 9.0, back);
    text(ui.painter(), rect.center(), Side::Center, label, font(14.0, Bold), ink);
    r
}

/// 폭을 모두 쓰는 한 줄.
pub fn strip(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover()).0
}
