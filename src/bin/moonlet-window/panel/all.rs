//! 「전체」 탭. 모든 묶음을 찾고 정렬하는 표.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    self, Color32, CursorIcon, Rect, Role, ScrollArea, Sense, Stroke, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use moonlet::ask;
use moonlet::bank;
use moonlet::group::{Key, Kind, Usage};
use moonlet::store::mb;

use super::{By, View, left, pct, say};
use crate::feed::{Data, Frame, Open, Row};
use crate::icon::{Icon, icon};
use crate::settings::Lens;
use crate::theme::*;
use crate::unit::{self, Group, Piece, Unit, groups};

const LINE_HEIGHT: f32 = 36.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kinds {
    All,
    Dev,
    App,
    System,
    Bank,
}

const KINDS: [(Kinds, &str); 5] = [
    (Kinds::All, "모두"),
    (Kinds::Dev, "개발"),
    (Kinds::App, "앱"),
    (Kinds::System, "시스템"),
    (Kinds::Bank, "은행 보안"),
];

fn kind(key: &Key) -> Kinds {
    match key.kind {
        Kind::Dev | Kind::Agent | Kind::Docker => Kinds::Dev,
        Kind::System => Kinds::System,
        Kind::App if key.place == bank::PLACE => Kinds::Bank,
        Kind::App => Kinds::App,
    }
}

/// 표가 마지막으로 놓인 순서. 줄을 열어 두었거나 고르는 중이면 이대로 두어 누르려던 줄이 달아나지 않게 한다.
#[derive(Clone, Default)]
pub struct Order {
    /// 이 가운데 하나라도 바뀌면 다시 정렬한다.
    by: Option<(Kinds, By, String, Lens)>,
    rows: Vec<Open>,
}

/// 표의 한 줄.
struct Line {
    open: Open,
    /// 시험과 화면을 읽어 주는 프로그램이 쓰는 이름.
    title: String,
    name: String,
    extra: String,
    icon: Icon,
    usage: Usage,
    /// 접고 펼치는 줄이면 그 단위와 펼쳤는가.
    fold: Option<(Unit, bool)>,
    /// 펼친 단위 안의 줄인가.
    inside: bool,
}

impl Line {
    fn item(r: &Row) -> Self {
        let key = &r.usage.key;
        Self {
            open: Open::Item(key.clone()),
            title: key.title(),
            name: unit::label(key).to_owned(),
            extra: if matches!(key.kind, Kind::Dev | Kind::Agent) {
                unit::short(&key.place).into()
            } else {
                String::new()
            },
            icon: unit::icon(key),
            usage: r.usage.clone(),
            fold: None,
            inside: false,
        }
    }

    fn piece(p: &Piece<'_>, unit: &Unit) -> Self {
        let (name, at) = p.label();
        Self {
            open: p.open(unit),
            name: name.to_owned(),
            extra: at.to_owned(),
            usage: p.sum.clone(),
            inside: true,
            ..Self::item(p.row)
        }
    }

    fn unit(g: &Group<'_>, on: bool) -> Self {
        let name = g.unit.name();
        Self {
            open: Open::Unit(g.unit.clone()),
            title: name.clone(),
            name,
            extra: if g.sum.procs > 0 { format!("{}개", g.sum.procs) } else { String::new() },
            icon: g.unit.icon(),
            usage: g.sum.clone(),
            fold: (!g.pieces.is_empty()).then(|| (g.unit.clone(), on)),
            inside: false,
        }
    }
}

/// 단위마다의 줄과, 펼친 단위라면 그 안의 줄. 찾는 중에는 묶지 않고 맞는 것만 늘어놓는다.
fn lines(frame: &Frame, lens: Lens, kinds: Kinds, search: &str, unfolded: &HashSet<Unit>) -> Vec<Vec<Line>> {
    let fits = |r: &Row| kinds == Kinds::All || kind(&r.usage.key) == kinds;
    if !search.trim().is_empty() {
        return frame.rows.iter().filter(|r| fits(r) && matches(r, search)).map(|r| vec![Line::item(r)]).collect();
    }
    let mut out = Vec::new();
    for mut g in groups(frame, lens) {
        if g.unit == Unit::Outside {
            if matches!(kinds, Kinds::All | Kinds::System) {
                out.push(vec![Line::unit(&g, false)]);
            }
            continue;
        }
        g.pieces.retain(|p| fits(p.row));
        g.sum = Group::total(&g.pieces);
        match g.pieces.as_slice() {
            [] => {}
            // 하나뿐이면 펼칠 것이 없다.
            [p] if p.whole => out.push(vec![Line::item(p.row)]),
            all => {
                let on = unfolded.contains(&g.unit);
                let mut lines = vec![Line::unit(&g, on)];
                if on {
                    lines.extend(all.iter().map(|p| Line::piece(p, &g.unit)));
                }
                out.push(lines);
            }
        }
    }
    out
}

/// 이름, PID, 포트 가운데 하나라도 맞는가.
fn matches(r: &Row, search: &str) -> bool {
    let s = search.trim().to_lowercase();
    let key = &r.usage.key;
    if s.is_empty() || key.title().to_lowercase().contains(&s) || unit::label(key).contains(&s) {
        return true;
    }
    let number = s.parse::<u32>().ok();
    number.is_some_and(|n| r.more.ports.iter().any(|p| u32::from(*p) == n) || r.procs.iter().any(|c| c.id.pid == n))
        || r.procs.iter().any(|c| c.name.to_lowercase().contains(&s))
}

/// 이름 뒤에 놓이는 네 칸.
const COLUMNS: [(By, &str, f32); 4] =
    [(By::Cpu, "CPU", 150.0), (By::Mem, "메모리", 160.0), (By::Gpu, "GPU", 70.0), (By::Io, "디스크", 96.0)];

fn columns(rect: Rect) -> (Rect, [Rect; 4]) {
    let mut x = rect.right() - 14.0;
    let mut out = [Rect::NOTHING; 4];
    // 좁으면 CPU와 메모리만 남기고, 이름이 덜 잘리게 막대도 줄인다.
    let (shown, part) = if rect.width() < 660.0 { (2, 0.62) } else { (COLUMNS.len(), 1.0) };
    for (i, (_, _, w)) in COLUMNS.iter().enumerate().take(shown).rev() {
        let w = w * part;
        out[i] = Rect::from_min_max(pos2(x - w, rect.top()), pos2(x, rect.bottom()));
        x -= w + 12.0;
    }
    (Rect::from_min_max(pos2(rect.left() + 14.0, rect.top()), pos2(x, rect.bottom())), out)
}

pub fn ui(ui: &mut Ui, rect: Rect, data: &Data, lens: Lens, v: &mut View) {
    let width = choose_width(ui, &KINDS);
    choose(ui, pos2(rect.right() - width, rect.top()), 42.0, &KINDS, &mut v.kind);
    search(ui, Rect::from_min_max(rect.min, pos2(rect.right() - width - GAP, rect.top() + 42.0)), &mut v.search);
    let head = Rect::from_min_size(pos2(rect.left(), rect.top() + 48.0), vec2(rect.width(), 32.0));
    for (cell, (by, name, _)) in columns(head).1.into_iter().zip(COLUMNS).filter(|(c, _)| c.is_positive()) {
        let r = press(ui, cell, &format!("{name}순"));
        let on = v.sort == by;
        let f = font(14.0, if on { Bold } else { Regular });
        let color = if on || r.hovered() { INK } else { DIM };
        text(ui.painter(), cell.right_center() - vec2(10.0, 0.0), Side::Right, name, f, color);
        if r.clicked() {
            v.sort = by;
        }
    }
    let body = rect.with_min_y(head.bottom() + 2.0);
    let Some((_, _, frame)) = &data.now else {
        return say(ui.painter(), body, "값을 읽는 중입니다.");
    };
    let mut rows = lines(frame, lens, v.kind, &v.search, &v.unfolded);
    if rows.is_empty() {
        let s = match v.kind {
            _ if !v.search.trim().is_empty() => "찾는 것이 없습니다. 이름, 포트, PID로 찾을 수 있습니다.",
            Kinds::Bank => "은행 보안 프로그램이 돌고 있지 않습니다.",
            _ => "실행 중인 것이 없습니다.",
        };
        return say(ui.painter(), body, s);
    }
    let order = |l: &Line| (v.sort.of(&l.usage), mb(l.usage.mem));
    let sorted = |a: &Line, b: &Line| order(b).partial_cmp(&order(a)).unwrap_or(std::cmp::Ordering::Equal);
    rows.sort_by(|a, b| sorted(&a[0], &b[0]));
    rows.iter_mut().for_each(|all| all[1..].sort_by(sorted));
    let by = Some((v.kind, v.sort, v.search.clone(), lens));
    let aiming = ui.rect_contains_pointer(body) && ui.input(|i| i.pointer.time_since_last_movement() < 5.0);
    if v.order.by == by && (v.open.is_some() || aiming) {
        let places: HashMap<&Open, usize> = v.order.rows.iter().zip(0..).collect();
        let place = |l: &Line| places.get(&l.open).copied().unwrap_or(usize::MAX);
        rows.sort_by_key(|all| place(&all[0]));
        rows.iter_mut().for_each(|all| all[1..].sort_by_key(place));
    }
    let most = |by: By, least: f64| rows.iter().map(|all| by.of(&all[0].usage)).fold(least, f64::max);
    let most = (most(By::Cpu, 10.0), most(By::Mem, 500.0));
    let rows: Vec<Line> = rows.into_iter().flatten().collect();
    v.order = Order { by, rows: rows.iter().map(|l| l.open.clone()).collect() };
    let mut inner = ui.new_child(UiBuilder::new().max_rect(body));
    ScrollArea::vertical().id_salt("table").auto_shrink(false).show_rows(
        &mut inner,
        LINE_HEIGHT,
        rows.len(),
        |ui, seen| {
            for r in &rows[seen] {
                line(ui, r, most, v);
            }
        },
    );
}

fn search(ui: &mut Ui, rect: Rect, s: &mut String) {
    ui.painter().rect_filled(rect, 10.0, SOFT);
    icon(ui.painter(), pos2(rect.left() + 24.0, rect.center().y), 20.0, Icon::Find, DIM);
    let edit = egui::TextEdit::singleline(s)
        .hint_text(egui::RichText::new("이름이나 포트").color(DIM))
        .font(font(16.0, Regular))
        .frame(egui::Frame::NONE)
        .desired_width(f32::INFINITY);
    left(ui, Rect::from_min_max(rect.min + vec2(44.0, 0.0), rect.max - vec2(12.0, 0.0)), |ui| {
        let r = ui.add(edit);
        r.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "찾기"));
    });
}

fn line(ui: &mut Ui, l: &Line, most: (f64, f64), v: &mut View) {
    let u = &l.usage;
    let on = v.open.as_ref() == Some(&l.open);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), LINE_HEIGHT), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &l.title));
    let y = rect.center().y;
    let (name, cells) = columns(rect);
    // 줄을 누르면 옆 칸이 열리고, 앞의 화살표를 누르면 안의 것이 펼쳐진다.
    let fold = l.fold.as_ref().map(|(unit, open)| {
        let spot = Rect::from_center_size(pos2(name.left() + 8.0, y), vec2(36.0, LINE_HEIGHT));
        let r = press(ui, spot, &format!("{} {}", l.title, if *open { "접기" } else { "펼치기" }));
        (unit, *open, r)
    });
    let p = ui.painter();
    if on || resp.hovered() || resp.has_focus() {
        p.rect_filled(rect, 8.0, SOFT);
    }
    if let Some((unit, open, r)) = fold {
        let color = if r.hovered() || r.has_focus() { INK } else { DIM };
        let which = if open { Icon::Unfolded } else { Icon::Shut };
        icon(p, pos2(name.left() + 8.0, y), 16.0, which, color);
        if r.clicked() && !v.unfolded.remove(unit) {
            v.unfolded.insert(unit.clone());
        }
    }
    let start = name.left() + if l.inside { 48.0 } else { 24.0 };
    if l.inside {
        p.vline(name.left() + 33.0, rect.y_range(), Stroke::new(1.0, BAND));
    }
    icon(p, pos2(start + 10.0, y), 18.0, l.icon, DIM);
    let at = start + 32.0;
    let w = fit(p, pos2(at, y), Side::Left, &l.name, font(15.0, Medium), INK, name.right() - at);
    if !l.extra.is_empty() {
        let x = at + w + 8.0;
        fit(p, pos2(x, y), Side::Left, &l.extra, font(14.0, Regular), DIM, (name.right() - x).max(0.0));
    }
    let faint = Color32::from_rgb(114, 120, 127);
    let value = |rect: Rect, s: Option<String>, part: Option<(f64, Color32)>| {
        if !rect.is_positive() {
            return;
        }
        let bar = rect.shrink2(vec2(0.0, 5.0));
        if let Some((part, color)) = part {
            let w = part.clamp(0.0, 1.0) as f32 * bar.width();
            if w >= 1.0 {
                p.rect_filled(bar.with_max_x(bar.left() + w), 6.0, color);
            }
        }
        let color = if s.is_some() { INK } else { faint };
        let s = s.unwrap_or_else(|| "–".into());
        num(p, pos2(rect.right() - 10.0, y), Side::Right, &s, font(15.0, Bold), color);
    };
    let [cpu, mem, gpu, io] = cells;
    let grey = Color32::from_rgb(80, 84, 90);
    value(cpu, (u.cpu >= 0.05).then(|| pct(u.cpu)), Some((u.cpu / most.0, grey)));
    let used = By::Mem.of(u);
    value(mem, Some(ask::gb(used)), Some((used / most.1, Color32::from_rgb(60, 85, 127))));
    value(gpu, (u.gpu >= 0.5).then(|| pct(u.gpu)), None);
    value(io, (u.io >= 100_000.0).then(|| format!("{}/s", ask::size(u.io))), None);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        v.open(if on { None } else { Some(l.open.clone()) });
    }
}
