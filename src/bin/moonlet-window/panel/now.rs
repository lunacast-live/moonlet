//! 「지금」 탭. 많이 쓰는 것일수록 큰 조각으로 보인다.

use std::collections::HashMap;

use eframe::egui::{
    Color32, CornerRadius, CursorIcon, Painter, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};
use moonlet::ask;
use moonlet::store::{Event, What, mb};

use super::{By, Tab, View, pct, say};
use crate::feed::{Data, Frame, Open, mem_pct};
use crate::icon::{Icon, icon};
use crate::settings::{Lens, Metric};
use crate::theme::*;
use crate::unit::{Group, Unit, groups};
use crate::widget;

/// 이보다 많으면 「나머지」로 합친다.
const MOST: usize = 14;
/// 전체의 이만큼도 안 쓰는 것은 조각으로 만들지 않는다.
const LEAST_PART: f64 = 0.018;
/// 드라이브 하나를 줄이지 않고 쓸 수 있는 폭.
const DRIVE: f32 = 150.0;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Tile {
    Unit(Unit),
    Rest,
    /// 프로세스 목록에 잡히기 전에 끝나 이름을 모르는 것.
    Gone,
}

impl Tile {
    fn name(&self) -> String {
        match self {
            Tile::Unit(u) => u.name(),
            Tile::Rest => "나머지".into(),
            Tile::Gone => "금방 꺼진 것들".into(),
        }
    }

    fn icon(&self) -> Icon {
        match self {
            Tile::Unit(u) => u.icon(),
            Tile::Rest => Icon::Rest,
            Tile::Gone => Icon::Windows,
        }
    }
}

/// 지도에 놓인 조각. 값이 2초마다 출렁여도 자리가 덜 바뀌게 앞의 값과 섞고 순서를 되도록 지킨다.
#[derive(Default)]
pub struct Map {
    seen: Option<(By, Lens, i64)>,
    values: HashMap<Tile, f64>,
    tiles: Vec<(Tile, f64)>,
}

impl Map {
    /// `hold`이면 값만 바꾸고 조각은 옮기지 않는다. 누르려던 것이 달아나지 않게 한다.
    fn update(&mut self, groups: &[Group<'_>], cpu: f64, seen: (By, Lens, i64), hold: bool) {
        if self.seen == Some(seen) {
            return;
        }
        let (by, lens, t) = seen;
        let fresh = self.seen.is_none_or(|(b, l, last)| b != by || l != lens || t - last > 10);
        self.seen = Some(seen);
        let mut raw: HashMap<Tile, f64> = groups.iter().map(|g| (Tile::Unit(g.unit.clone()), by.of(&g.sum))).collect();
        if by == By::Cpu {
            let known: f64 = raw.values().sum();
            raw.insert(Tile::Gone, (cpu - known).max(0.0));
        }
        if fresh {
            self.values = raw;
            self.tiles.clear();
        } else {
            for (tile, v) in &mut self.values {
                *v = *v * 0.6 + raw.remove(tile).unwrap_or_default() * 0.4;
            }
            self.values.extend(raw.into_iter().map(|(tile, v)| (tile, v * 0.4)));
        }
        let used: f64 = self.values.values().sum();
        self.values.retain(|_, v| *v > used * 1e-4);
        if !hold || fresh {
            self.arrange(used);
        }
    }

    fn arrange(&mut self, used: f64) {
        let mut all: Vec<(Tile, f64)> = self.values.iter().map(|(t, v)| (t.clone(), *v)).collect();
        all.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut big: Vec<(Tile, f64)> =
            all.iter().take(MOST).filter(|(_, v)| *v >= used * LEAST_PART).cloned().collect();
        let rest = used - big.iter().map(|(_, v)| v).sum::<f64>();
        let place = |t: &Tile| self.tiles.iter().position(|(o, _)| o == t).unwrap_or(usize::MAX);
        big.sort_by_key(|(t, _)| place(t));
        // 눈에 띄게 커진 것만 앞으로 옮긴다.
        for _ in 0..big.len() {
            for i in 1..big.len() {
                if big[i].1 > big[i - 1].1 * 1.2 {
                    big.swap(i, i - 1);
                }
            }
        }
        if rest > used * LEAST_PART / 2.0 {
            big.push((Tile::Rest, rest));
        }
        self.tiles = big;
    }

    fn value(&self, tile: &Tile, area: f64) -> f64 {
        if *tile == Tile::Rest { area } else { self.values.get(tile).copied().unwrap_or_default() }
    }
}

pub fn ui(ui: &mut Ui, rect: Rect, data: &Data, lens: Lens, v: &mut View) {
    let Some((_, t, frame)) = &data.now else {
        return say(ui.painter(), rect, "값을 읽는 중입니다.");
    };
    let rect = rect.with_min_y(rect.top() + going(ui, rect, data, v));
    let top = rect.with_max_y(rect.top() + 90.0);
    for (cell, by) in cells(top, 2).zip([By::Cpu, By::Mem]) {
        big(ui, cell, frame, by, v);
    }
    let drives = &data.past.drives;
    let in_row = ((rect.width() + GAP) / (DRIVE + GAP)).floor().clamp(1.0, 6.0) as usize;
    let rows = drives.len().div_ceil(in_row);
    let floor = rect.bottom() - rows as f32 * (64.0 + GAP);
    let small = Rect::from_min_max(pos2(rect.left(), floor + GAP - 42.0 - GAP), pos2(rect.right(), floor));
    for (cell, m) in cells(small, 3).zip([Metric::Gpu, Metric::Disk, Metric::Net]) {
        little(ui, cell, frame, m);
    }
    for (i, row) in drives.chunks(in_row).enumerate() {
        let y = floor + GAP + i as f32 * (64.0 + GAP);
        let line = Rect::from_min_size(pos2(rect.left(), y), vec2(rect.width(), 64.0));
        for (cell, d) in cells(line, row.len()).zip(row) {
            drive(ui, cell, d);
        }
    }
    let stage = Rect::from_min_max(top.left_bottom() + vec2(0.0, GAP), small.right_top() - vec2(0.0, GAP));
    map(ui, stage, data, frame, (v.by, lens, *t), v);
}

/// 평소와 다르게 계속되는 일. 적게 쓰는 프로그램의 일은 지도에 나오지 않으므로 따로 보인다. 차지한 높이를 돌려준다.
fn going(ui: &mut Ui, rect: Rect, data: &Data, v: &mut View) -> f32 {
    const HIGH: f32 = 36.0;
    const SPACE: f32 = 8.0;
    let events = &data.past.events;
    if events.is_empty() {
        return 0.0;
    }
    let (bold, plain) = (font(14.0, Bold), font(14.0, Regular));
    let mut all: Vec<(String, String, Option<Unit>)> = events
        .iter()
        .map(|e| {
            let unit = Unit::of_event(e);
            (unit.name(), super::past::said(e), Some(unit))
        })
        .collect();
    let width = |(name, said, _): &(String, String, Option<Unit>)| {
        (wide(ui.painter(), name, &bold) + wide(ui.painter(), said, &plain) + 50.0).min(rect.width())
    };
    let lay = |all: &[(String, String, Option<Unit>)]| {
        let mut at = rect.min;
        let mut out = Vec::new();
        for one in all {
            let w = width(one);
            if at.x > rect.left() && at.x + w > rect.right() {
                at = pos2(rect.left(), at.y + HIGH + SPACE);
            }
            out.push(Rect::from_min_size(at, vec2(w, HIGH)));
            at.x += w + SPACE;
        }
        out
    };
    // 두 줄을 넘으면 나머지는 「지난 일」에서 본다.
    let mut cells = lay(&all);
    let mut left = 0;
    while cells.last().is_some_and(|c| c.top() > rect.top() + HIGH + SPACE + 1.0) {
        all.truncate(events.len() - left - 1);
        left += 1;
        all.push(("그 밖에".into(), format!("{left}건"), None));
        cells = lay(&all);
    }
    for (i, (cell, (name, said, unit))) in cells.iter().zip(&all).enumerate() {
        let r = ui.interact(*cell, ui.scope_id().with(("going", i)), Sense::click());
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}: {said}")));
        let p = ui.painter().with_clip_rect(*cell);
        p.rect_filled(*cell, 10.0, if r.hovered() || r.has_focus() { LINE } else { SOFT });
        let y = cell.center().y;
        p.circle_filled(pos2(cell.left() + 16.0, y), 4.0, HOT);
        let x = cell.left() + 28.0;
        let x = x + fit(&p, pos2(x, y), Side::Left, name, bold.clone(), INK, cell.right() - 14.0 - x) + 8.0;
        fit(&p, pos2(x, y), Side::Left, said, plain.clone(), INK, (cell.right() - 12.0 - x).max(0.0));
        let r = r.on_hover_cursor(CursorIcon::PointingHand);
        if r.clicked() {
            v.reveal(unit.clone());
        }
        if unit.is_some() {
            r.on_hover_text(format!("{}\n{}", ask::when(&events[i]), ask::what(&events[i])));
        }
    }
    cells.last().map_or(0.0, |c| c.bottom() - rect.top() + GAP)
}

fn big(ui: &mut Ui, rect: Rect, frame: &Frame, by: By, v: &mut View) {
    let (m, color, part) = match by {
        By::Mem => (Metric::Mem, MEM, mem_pct(&frame.totals)),
        _ => (Metric::Cpu, INK, frame.totals.cpu),
    };
    let r = press(ui, rect, m.name());
    let p = ui.painter();
    p.rect_filled(rect, 14.0, if r.hovered() { LINE } else { SOFT });
    if v.by == by {
        p.rect_stroke(rect, 14.0, Stroke::new(2.0, INK), StrokeKind::Inside);
    }
    let inner = rect.shrink2(vec2(16.0, 0.0));
    let x =
        inner.left() + text(p, pos2(inner.left(), rect.top() + 38.0), Side::Left, m.name(), font(15.0, Medium), INK);
    if by == By::Mem {
        let gb = |b: u64| mb(b) / 1024.0;
        let s = format!("{:.0} / {:.0}GB", gb(frame.totals.mem_used), gb(frame.totals.mem_total));
        num(p, pos2(x + 10.0, rect.top() + 38.0), Side::Left, &s, font(14.0, Regular), DIM);
    }
    let at = pos2(inner.right(), rect.top() + 33.0);
    num(p, at, Side::Right, &widget::value(m, frame), font(34.0, Bold), INK);
    let line = Rect::from_min_max(pos2(inner.left(), rect.top() + 62.0), pos2(inner.right(), rect.top() + 74.0));
    gauge(p, line, part / 100.0, color);
    if r.clicked() {
        v.by = by;
    }
    if by == By::Mem && frame.totals.commit_total > 0 {
        let gb = |b: u64| mb(b) / 1024.0;
        r.on_hover_text(format!(
            "프로그램들이 예약한 메모리는 {:.0} / {:.0}GB입니다. 이 한도가 차면 새 프로그램이 켜지지 않습니다.",
            gb(frame.totals.commit_used),
            gb(frame.totals.commit_total)
        ));
    }
}

fn little(ui: &mut Ui, rect: Rect, frame: &Frame, m: Metric) {
    let p = ui.painter();
    p.rect_filled(rect, 12.0, SOFT);
    let y = rect.center().y;
    let (l, r) = (rect.left() + 16.0, rect.right() - 16.0);
    // 디스크가 여럿이면 가장 바쁜 것의 값이다.
    let label = match m {
        Metric::Disk if !frame.rates.disk_name.is_empty() => format!("{} {}", m.name(), frame.rates.disk_name),
        _ => m.name().to_owned(),
    };
    let x = l + text(p, pos2(l, y), Side::Left, &label, font(15.0, Regular), DIM);
    num(p, pos2(r, y), Side::Right, &widget::value(m, frame), font(16.0, Bold), INK);
    let part = match m {
        Metric::Gpu => frame.rates.gpu,
        Metric::Disk => frame.rates.disk,
        _ => return,
    };
    let line = Rect::from_min_max(pos2(x + 14.0, y - 4.0), pos2(r - 54.0, y + 4.0));
    if line.width() > 40.0 {
        gauge(p, line, part / 100.0, INK);
    }
}

fn drive(ui: &mut Ui, rect: Rect, d: &moonlet::drive::Drive) {
    let used = 1.0 - d.free as f64 / d.total.max(1) as f64;
    let said = format!("{} 남음 / {}", ask::room(d.free), ask::room(d.total));
    let r = ui.interact(rect, ui.scope_id().with(("drive", &d.name)), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{} {said}", d.name)));
    let p = ui.painter();
    p.rect_filled(rect, 12.0, SOFT);
    let inner = rect.shrink2(vec2(14.0, 0.0));
    let y = rect.top() + 23.0;
    let w = text(p, pos2(inner.left(), y), Side::Left, &d.name, font(17.0, Bold), INK);
    let color = if d.low() { HOT } else { DIM };
    // 좁으면 전체 크기는 막대와 설명에 맡긴다.
    let (f, room) = (font(13.0, Regular), inner.width() - w - 8.0);
    let short = format!("{} 남음", ask::room(d.free));
    let shown = if num_width(p, &said, &f) <= room { &said } else { &short };
    fit(p, pos2(inner.right(), y), Side::Right, shown, f, color, room);
    let line = Rect::from_min_max(pos2(inner.left(), rect.bottom() - 21.0), pos2(inner.right(), rect.bottom() - 11.0));
    gauge(p, line, used, if d.low() { HOT } else { Color32::from_rgb(154, 163, 173) });
    r.on_hover_text(format!("{} 가운데 {}를 썼습니다.", ask::room(d.total), ask::room(d.total - d.free)));
}

/// 조각에서 평소와 다른 일.
struct Odd<'a> {
    event: &'a Event,
    /// 조각의 크기가 그 일 때문이라고 할 만큼 큰가. 아니면 조각을 칠하지 않고 점만 찍는다.
    most: bool,
}

/// 지도가 메모리를 보이면 메모리의 일만, CPU를 보이면 CPU의 일만 고른다.
fn odd<'a>(events: &'a [Event], g: &Group<'_>, by: By) -> Option<Odd<'a>> {
    let fits = |e: &&Event| match by {
        By::Mem => matches!(e.what, What::Memory | What::Growing),
        _ => matches!(e.what, What::Cpu | What::Relaunched),
    };
    let found = events.iter().filter(fits).filter_map(|e| {
        let p = g.pieces.iter().find(|p| Some(&p.row.usage.key) == e.item.as_ref())?;
        let value = by.of(&p.sum);
        // 묶음을 여러 프로그램으로 나눴으면 그 일은 가장 많이 쓴 쪽의 것이다.
        (value * 2.0 >= by.of(&p.row.usage)).then_some((e, value))
    });
    let (event, value) = found.max_by(|a, b| a.1.total_cmp(&b.1))?;
    Some(Odd { event, most: value * 3.0 >= by.of(&g.sum) })
}

fn map(ui: &mut Ui, stage: Rect, data: &Data, frame: &Frame, seen: (By, Lens, i64), v: &mut View) {
    let aiming = ui.rect_contains_pointer(stage) && ui.input(|i| i.pointer.time_since_last_movement() < 1.5);
    let all = groups(frame, seen.1);
    v.map.update(&all, frame.totals.cpu, seen, aiming);
    ui.painter().rect_filled(stage, 10.0, DEEP);
    let hot: HashMap<&Unit, Odd<'_>> =
        all.iter().filter_map(|g| Some((&g.unit, odd(&data.past.events, g, v.by)?))).collect();
    let mut clicked = None;
    for (rect, i) in squarify(&v.map.tiles, stage) {
        let (tile, area) = &v.map.tiles[i];
        let value = v.map.value(tile, *area);
        let found = match tile {
            Tile::Unit(u) => hot.get(u),
            _ => None,
        };
        let event = found.filter(|o| o.most).map(|o| o.event);
        let rect = rect.shrink(2.0);
        let shown = if v.by == By::Mem { ask::gb(value) } else { pct(value) };
        let r = press(ui, rect, &format!("{} {shown}", tile.name()));
        let (mut back, ink) = match (event, tile) {
            (Some(_), _) => (HOT, DARK),
            (None, Tile::Unit(u)) if *u != Unit::Outside => tone(v.by, value),
            _ => (LINE, INK),
        };
        if r.hovered() || r.has_focus() {
            back = back.lerp_to_gamma(INK, 0.12);
        }
        let p = ui.painter().with_clip_rect(rect);
        p.rect_filled(rect, CornerRadius::same(7), back);
        draw(&p, rect, tile, &shown, event, ink);
        if event.is_none() && found.is_some() && rect.width() > 40.0 {
            let at = rect.right_top() + vec2(-12.0, 12.0);
            p.circle(at, 5.0, HOT, Stroke::new(1.5, DARK));
        }
        if r.clicked() {
            clicked = Some(tile.clone());
        }
        let help = match (tile, found.map(|o| o.event)) {
            (Tile::Gone, _) => "켜지자마자 꺼져서 이름을 알 수 없는 프로그램들이 쓴 CPU입니다.".into(),
            (Tile::Rest, _) => "조금씩 쓰는 것을 모두 더한 값입니다. 누르면 전체 목록이 나옵니다.".into(),
            (_, Some(e)) => format!("{} {shown}\n{} {}", tile.name(), ask::when(e), ask::what(e)),
            _ => format!("{} {shown}", tile.name()),
        };
        r.on_hover_text(help);
    }
    match clicked {
        Some(Tile::Unit(u)) => v.open(Some(Open::Unit(u))),
        Some(Tile::Rest) => {
            v.sort = v.by;
            v.tab = Tab::All;
            v.open(None);
        }
        _ => {}
    }
}

fn draw(p: &Painter, rect: Rect, tile: &Tile, shown: &str, event: Option<&Event>, ink: Color32) {
    let (w, h) = (rect.width(), rect.height());
    if w < 76.0 || h < 34.0 {
        if w > 24.0 && h > 22.0 {
            icon(p, rect.center(), 18.0, tile.icon(), ink);
        }
        return;
    }
    let name = tile.name();
    // 좁은 조각에서는 낱말 가운데가 끊기지 않게 앞의 말을 뺀다.
    let name = if w < 130.0 { name.strip_prefix("Windows ").unwrap_or(&name) } else { &name };
    let mut at = rect.min + vec2(12.0, 10.0);
    let mut width = w - 24.0;
    if w > 130.0 {
        icon(p, at + vec2(9.0, 10.0), 18.0, tile.icon(), ink);
        at.x += 26.0;
        width -= 26.0;
    }
    if h < 74.0 {
        let size = font(15.0, Bold);
        let used = num(p, pos2(rect.right() - 12.0, rect.center().y), Side::Right, shown, size.clone(), ink);
        if width - used > 48.0 {
            fit(p, pos2(at.x, rect.center().y), Side::Left, name, size, ink, width - used - 8.0);
        } else if w <= 130.0 && width - used > 20.0 {
            icon(p, pos2(at.x + 8.0, rect.center().y), 16.0, tile.icon(), ink);
        }
        return;
    }
    let size = number(w, h);
    let lines = if h > size + 60.0 { 2 } else { 1 };
    let mut y = at.y + wrap(p, at, name, font(15.0, Bold), ink, width, lines) + 4.0;
    num(p, pos2(rect.left() + 12.0, y + size * 0.6), Side::Left, shown, font(size, Bold), ink);
    y += size * 1.2 + 4.0;
    if let Some(e) = event.filter(|_| h - (y - rect.top()) > 24.0) {
        wrap(p, pos2(rect.left() + 12.0, y), &super::past::said(e), font(14.0, Bold), ink, w - 24.0, 2);
    }
}

/// 조각에 쓰는 숫자의 크기. 몇 단계만 쓴다.
/// egui는 글자 그림을 크기마다 따로 만들어 쌓으므로, 폭에 맞춰 조금씩 바꾸면 그래픽 메모리가 1GB까지 는다.
fn number(w: f32, h: f32) -> f32 {
    ((w / 4.2).min(h / 2.9) / 4.0).floor().clamp(5.0, 13.0) * 4.0
}

/// 많이 쓸수록 밝고 진하다.
fn tone(by: By, value: f64) -> (Color32, Color32) {
    let f = (value / if by == By::Mem { 3200.0 } else { 22.0 }).powf(0.62).min(1.0) as f32;
    let back = match by {
        By::Mem => hsl(217.0, 0.38 + 0.62 * f, 0.26 + 0.48 * f),
        _ => hsl(212.0, 0.08 + 0.04 * f, 0.22 + 0.72 * f),
    };
    let (dark, light) = (contrast(back, DARK), contrast(back, INK));
    (back, if dark > light { DARK } else { INK })
}

fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let v = l + s * l.min(1.0 - l);
    let s = if v > 0.0 { 2.0 * (1.0 - l / v) } else { 0.0 };
    let f = |n: f32| {
        let k = (n + h / 60.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0).round() as u8
    };
    Color32::from_rgb(f(5.0), f(3.0), f(1.0))
}

fn contrast(a: Color32, b: Color32) -> f32 {
    let light = |c: Color32| {
        let f = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    };
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// 넓이가 값에 비례하고 되도록 정사각형에 가까운 조각으로 나눈다(Bruls 외, Squarified Treemaps).
/// 조각과 그것이 `all`의 몇 번째인지를 돌려준다.
fn squarify<T>(all: &[(T, f64)], area: Rect) -> Vec<(Rect, usize)> {
    let total: f64 = all.iter().map(|(_, v)| v).sum();
    let mut out = Vec::new();
    if total <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return out;
    }
    let size: Vec<f32> = all.iter().map(|(_, v)| (v / total) as f32 * area.width() * area.height()).collect();
    let (mut left, mut i) = (area, 0);
    while i < size.len() {
        let side = left.width().min(left.height()).max(1.0);
        let worst = |row: &[f32]| {
            let sum: f32 = row.iter().sum();
            row.iter().map(|a| (side * side * a / (sum * sum)).max(sum * sum / (side * side * a))).fold(0.0, f32::max)
        };
        let mut n = 1;
        while i + n < size.len() && worst(&size[i..=i + n]) <= worst(&size[i..i + n]) {
            n += 1;
        }
        let row = &size[i..i + n];
        let sum: f32 = row.iter().sum();
        let depth = sum / side;
        let across = left.width() >= left.height();
        let mut o = 0.0;
        for (k, a) in row.iter().enumerate() {
            let len = a / sum * side;
            let rect = if across {
                Rect::from_min_size(left.min + vec2(0.0, o), vec2(depth, len))
            } else {
                Rect::from_min_size(left.min + vec2(o, 0.0), vec2(len, depth))
            };
            out.push((rect, i + k));
            o += len;
        }
        if across {
            left.min.x += depth;
        } else {
            left.min.y += depth;
        }
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 조각의_넓이는_값에_비례하고_겹치지_않는다() {
        let all = [("a", 6.0), ("b", 6.0), ("c", 4.0), ("d", 3.0), ("e", 2.0), ("f", 2.0), ("g", 1.0)];
        let area = Rect::from_min_size(pos2(10.0, 20.0), vec2(600.0, 400.0));
        let tiles = squarify(&all, area);
        assert_eq!(tiles.len(), all.len());
        for (r, i) in &tiles {
            assert!((r.area() - 10_000.0 * all[*i].1 as f32).abs() < 5.0, "{i} {r}");
            assert!(area.expand(0.1).contains_rect(*r));
            assert!(tiles.iter().all(|(o, j)| i == j || !o.shrink(0.1).intersects(r.shrink(0.1))));
        }
        assert!(squarify(&[("a", 0.0)], area).is_empty());
    }

    #[test]
    fn 조금_출렁이는_동안에는_순서를_지킨다() {
        let tile = |n: &str| Tile::Unit(Unit::App(n.into()));
        let mut map = Map::default();
        let names = |m: &Map| m.tiles.iter().map(|(t, _)| t.name()).collect::<Vec<_>>();
        for (a, b, first) in [(10.0, 9.0, "a"), (10.0, 11.0, "a"), (10.0, 13.0, "b"), (12.0, 13.0, "b")] {
            map.values = HashMap::from([(tile("a"), a), (tile("b"), b)]);
            map.arrange(a + b);
            assert_eq!(names(&map)[0], first, "{a} {b}");
        }
    }

    #[test]
    fn 조각의_숫자는_몇_가지_크기만_쓴다() {
        let all: std::collections::HashSet<u32> =
            (0..9000).map(|i| number(70.0 + (i % 97) as f32 * 9.3, 74.0 + i as f32 * 0.07) as u32).collect();
        assert!(all.len() <= 9 && all.contains(&20) && all.contains(&52), "{all:?}");
    }

    #[test]
    fn 조각_위의_글자는_늘_읽힌다() {
        for by in [By::Cpu, By::Mem] {
            for i in 0..=100 {
                let (back, ink) = tone(by, f64::from(i) * 40.0);
                assert!(contrast(back, ink) >= 4.0, "{by:?} {i}");
                let (back, ink) = tone(by, f64::from(i) * 0.25);
                assert!(contrast(back, ink) >= 4.0, "{by:?} {i}");
            }
        }
    }
}
