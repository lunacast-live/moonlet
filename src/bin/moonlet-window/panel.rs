//! 펼친 창.

use std::collections::{HashMap, HashSet};

use eframe::egui::{
    self, Align, Color32, CursorIcon, Layout, Rect, Role, ScrollArea, Sense, Stroke, Ui, UiBuilder, ViewportCommand,
    WidgetInfo, pos2, vec2,
};
use moonlet::ask;
use moonlet::bank;
use moonlet::detect;
use moonlet::group::{Key, Kind};
use moonlet::sample::ProcId;
use moonlet::store::{Event, What, mb};

use crate::feed::{Away, Data, Frame, Past, Point, Row, Want, gap_after, hour};
use crate::settings::{Metric, Settings, Shape};
use crate::theme::*;
use crate::widget;

const SPANS: [(i64, &str); 3] = [(3600, "1시간"), (6 * 3600, "6시간"), (24 * 3600, "24시간")];
/// 처음에 보여 줄 줄 수. 나머지는 눌러야 나온다.
const FEW_EVENTS: usize = 4;
const FEW_ROWS: usize = 8;
const FEW_CHILDREN: usize = 8;
const GAP: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    All,
    Dev,
    Docker,
    App,
    Quiet,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sort {
    Odd,
    Cpu,
    Mem,
    Gpu,
    Io,
}

pub enum Act {
    Collapse,
    End(Vec<ProcId>),
    /// 우선순위를 낮추거나(`true`) 되돌린다.
    Slow(Vec<ProcId>, bool),
    /// 이름과 컨테이너 ID.
    Stop(String, Vec<String>),
}

pub struct View {
    pub span: i64,
    pub at: Option<i64>,
    pub open: Option<Key>,
    pub tab: Tab,
    pub sort: Sort,
    pub search: String,
    /// 막 펼쳤다. 맨 위부터 보인다.
    fresh: bool,
    /// 누른 사건의 줄이 보이게 옮겨야 한다.
    reveal: bool,
    options: bool,
    more_events: bool,
    more_rows: HashSet<String>,
    /// 「정말 종료할까요」를 보여 주고 있는 묶음.
    confirm: Option<Key>,
    order: Order,
    /// 종료한 뒤의 결과나 단축키 안내.
    pub notice: Option<String>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            span: 6 * 3600,
            at: None,
            open: None,
            tab: Tab::All,
            sort: Sort::Odd,
            search: String::new(),
            fresh: true,
            reveal: false,
            options: false,
            more_events: false,
            more_rows: HashSet::new(),
            confirm: None,
            order: Order::default(),
            notice: None,
        }
    }
}

/// 목록이 마지막으로 놓인 순서. 줄을 펼쳐 둔 동안에는 이대로 두어 단추가 달아나지 않게 한다.
#[derive(Clone, Default)]
struct Order {
    /// 이 가운데 하나라도 바뀌면 다시 정렬한다.
    by: Option<(Tab, Sort, Option<i64>, String)>,
    rows: Vec<Key>,
    names: Vec<String>,
}

impl View {
    /// 접었다 다시 열면 지금 시각부터 보인다. 고른 기간과 정렬은 남긴다.
    pub fn closed(&self) -> Self {
        Self { span: self.span, tab: self.tab, sort: self.sort, ..Self::default() }
    }

    pub fn want(&self, big: bool, seen: i64) -> Want {
        Want { big, span: self.span, at: self.at, open: self.open.clone(), seen }
    }
}

pub fn ui(ui: &mut Ui, data: &Data, s: &mut Settings, v: &mut View) -> Option<Act> {
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 14.0, BACK);
    let mut act = None;
    // 찾는 중의 Esc는 창을 접지 않고 찾기만 끝낸다.
    if !v.search.is_empty() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        v.search.clear();
    }
    bar(ui, v, &mut act);
    if v.options {
        // 내려가 있을 때 눌러도 보이도록 스크롤 밖에 둔다.
        egui::Frame::new().inner_margin(egui::Margin { left: 22, right: 22, top: 12, bottom: 0 }).show(ui, |ui| {
            options(ui, s);
        });
    }
    let mut scroll = ScrollArea::vertical().auto_shrink(false);
    if std::mem::take(&mut v.fresh) {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll.show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(22, 18)).show(ui, |ui| {
            if let Some(n) = &v.notice {
                notice(ui, n);
            }
            if let Some(e) = &data.past.error {
                notice(ui, &format!("기록을 읽지 못했습니다: {e}"));
            } else if data.now.is_some() && !data.past.recording {
                notice(ui, "수집기가 멈춰 있어 기록이 쌓이지 않습니다. 지금 값은 이 창이 직접 읽은 것입니다.");
            }
            let now = data.now.as_ref().map(|(_, t, _)| *t).unwrap_or_default();
            // 지난 시각의 답이 아직 오지 않았으면 「없음」이 아니라 앞의 화면을 유지한다.
            let past = data.past.at.as_ref().filter(|(t, _)| Some(*t) == v.at);
            let frame: Option<&Frame> = match (v.at, past) {
                (None, _) => data.now.as_ref().map(|(_, _, f)| f.as_ref()),
                (Some(_), Some((_, f))) => f.as_ref(),
                (Some(_), None) => data.past.at.as_ref().and_then(|(_, f)| f.as_ref()),
            };
            numbers(ui, data, s, v, frame);
            happenings(ui, &data.past, s, v);
            chart(ui, &data.past, v, now);
            list(ui, data, v, frame, now, &mut act);
        });
    });
    edges(ui, rect);
    act
}

fn bar(ui: &mut Ui, v: &mut View, act: &mut Option<Act>) {
    let rect = strip(ui, 48.0);
    // 끌기만 받으면 단추를 누르는 순간 창 옮기기가 시작돼 단추가 눌리지 않는다.
    let drag = ui.interact(rect, ui.scope_id().with("bar"), Sense::click_and_drag());
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    text(ui.painter(), pos2(rect.left() + 22.0, rect.center().y), Side::Left, "Moonlet", font(16.0, Bold), INK);
    ui.painter().hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, LINE));
    right(ui, rect.shrink2(vec2(12.0, 8.0)), |ui| {
        if chip(ui, "작게 접기", false).clicked() {
            *act = Some(Act::Collapse);
        }
        ui.add_space(4.0);
        if chip(ui, "설정", v.options).clicked() {
            v.options = !v.options;
        }
        // 위의 큰 숫자도 지난 값이므로 어디로 내려가 있든 보이게 한다.
        if let Some(t) = v.at {
            ui.add_space(12.0);
            if chip(ui, "지금으로 돌아가기", true).clicked() {
                v.at = None;
            }
            let at = ui.min_rect().left_center() - vec2(12.0, 0.0);
            let said = format!("{}의 기록을 보는 중", ask::clock(t));
            text(ui.painter(), at, Side::Right, &said, font(14.0, Regular), DIM);
        }
    });
}

/// 이미 잡아 둔 자리 안에 단추를 놓는다. 다음 줄의 위치는 바꾸지 않는다.
fn right(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui)) {
    add(&mut ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::right_to_left(Align::Center))));
}

fn left(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui)) {
    add(&mut ui.new_child(UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center))));
}

fn notice(ui: &mut Ui, s: &str) {
    let rect = strip(ui, 40.0);
    ui.painter().rect_filled(rect, 10.0, SOFT);
    fit(
        ui.painter(),
        pos2(rect.left() + 16.0, rect.center().y),
        Side::Left,
        s,
        font(14.0, Regular),
        INK,
        rect.width() - 32.0,
    );
    ui.add_space(GAP);
}

fn options(ui: &mut Ui, s: &mut Settings) {
    egui::Frame::new().fill(SOFT).corner_radius(14).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        let line = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            let rect = strip(ui, 38.0);
            text(ui.painter(), rect.left_center(), Side::Left, label, font(14.0, Regular), DIM);
            left(ui, rect.with_min_x(rect.left() + 110.0), |ui| add(ui));
        };
        line(ui, "접힌 모양", &mut |ui| {
            for (shape, name) in Shape::ALL {
                if chip(ui, name, s.shape == shape).clicked() {
                    s.shape = shape;
                }
                ui.add_space(4.0);
            }
        });
        line(ui, "표시 항목", &mut |ui| {
            for m in Metric::ALL {
                if chip(ui, m.name(), s.show.contains(&m)).clicked() {
                    s.toggle(m);
                }
                ui.add_space(4.0);
            }
        });
        line(ui, "불투명도", &mut |ui| {
            ui.spacing_mut().slider_width = 180.0;
            let r = ui.add(egui::Slider::new(&mut s.opacity, 35..=100).show_value(false));
            r.widget_info(|| WidgetInfo::slider(true, f64::from(s.opacity), "불투명도"));
            ui.add_space(10.0);
            let at = ui.max_rect().left_center() + vec2(200.0, 0.0);
            num(ui.painter(), at, Side::Left, &format!("{}%", s.opacity), font(14.0, Medium), INK);
        });
        line(ui, "접힌 창", &mut |ui| {
            if chip(ui, "항상 위", s.topmost).clicked() {
                s.topmost = !s.topmost;
            }
            ui.add_space(4.0);
            if chip(ui, "클릭 통과", s.through).clicked() {
                s.through = !s.through;
            }
            let at = ui.max_rect().left_center() + vec2(170.0, 0.0);
            let help = "Ctrl+Alt+M 펼치기와 접기, Ctrl+Alt+N 클릭 통과";
            fit(ui.painter(), at, Side::Left, help, font(13.0, Regular), DIM, ui.max_rect().width() - 180.0);
        });
    });
    ui.add_space(GAP);
}

/// 폭을 똑같이 나눈 칸.
fn cells(rect: Rect, n: usize) -> impl Iterator<Item = Rect> {
    let w = (rect.width() - GAP * (n.max(1) - 1) as f32) / n.max(1) as f32;
    (0..n)
        .map(move |i| Rect::from_min_size(pos2(rect.left() + (w + GAP) * i as f32, rect.top()), vec2(w, rect.height())))
}

fn numbers(ui: &mut Ui, data: &Data, s: &Settings, v: &View, frame: Option<&Frame>) {
    let (main, rest): (Vec<Metric>, Vec<Metric>) = s.shown().into_iter().partition(|m| m.main());
    let show = |m: Metric| frame.map_or_else(|| "–".to_owned(), |f| widget::value(m, f));
    if !main.is_empty() {
        let row = strip(ui, 104.0);
        let p = ui.painter();
        for (cell, m) in cells(row, main.len()).zip(&main) {
            p.rect_filled(cell, 14.0, SOFT);
            let (l, r, y) = (cell.left() + 16.0, cell.right() - 16.0, cell.top() + 24.0);
            let mut x = l + text(p, pos2(l, y), Side::Left, m.name(), font(15.0, Medium), INK);
            if let (Metric::Mem, Some(f)) = (m, frame) {
                let gb = |b: u64| mb(b) / 1024.0;
                let s = format!("{:.1} / {:.0}GB", gb(f.totals.mem_used), gb(f.totals.mem_total));
                x += 10.0 + num(p, pos2(x + 10.0, y), Side::Left, &s, font(14.0, Regular), DIM);
            }
            let usual = match data.past.usual {
                Some((c, m2)) => {
                    let u = if *m == Metric::Cpu { c } else { m2 };
                    format!("평소 {:.0}~{:.0}%", u.lo, u.hi)
                }
                None => "평소를 배우는 중".into(),
            };
            if r - x > wide(p, &usual, &font(14.0, Regular)) + 10.0 {
                text(p, pos2(r, y), Side::Right, &usual, font(14.0, Regular), DIM);
            }
            let y = cell.top() + 68.0;
            num(p, pos2(l, y), Side::Left, &show(*m), font(42.0, Medium), INK);
            let graph = Rect::from_min_max(pos2(l + 118.0, y - 23.0), pos2(r, y + 23.0));
            let (by, color): (fn(&Point) -> f64, _) =
                if *m == Metric::Cpu { (|q| q.cpu, INK) } else { (|q| q.mem, MEM) };
            let recent: Vec<Point> = match v.at {
                None => hour(data).into(),
                Some(t) => data.past.points.iter().filter(|q| q.t > t - 3600 && q.t <= t).copied().collect(),
            };
            let end = v.at.or(recent.last().map(|q| q.t)).unwrap_or_default();
            curve(p, graph, &recent, (end - 3600, end), 100.0, by, Stroke::new(2.0, color));
        }
        ui.add_space(GAP);
    }
    if !rest.is_empty() {
        let row = strip(ui, 46.0);
        let p = ui.painter();
        for (cell, m) in cells(row, rest.len()).zip(&rest) {
            p.rect_filled(cell, 14.0, SOFT);
            let drive = frame.map(|f| f.rates.disk_name.as_str()).filter(|d| *m == Metric::Disk && !d.is_empty());
            let label = drive.map_or_else(|| m.name().to_owned(), |d| format!("{} {d}", m.name()));
            let y = cell.center().y;
            text(p, pos2(cell.left() + 16.0, y), Side::Left, &label, font(14.0, Regular), DIM);
            num(p, pos2(cell.right() - 16.0, y), Side::Right, &show(*m), font(17.0, Medium), INK);
        }
    }
    rooms(ui, &data.past);
    ui.add_space(20.0);
}

/// 드라이브마다 남은 공간. 지난 시각을 보고 있어도 지금 값이다.
fn rooms(ui: &mut Ui, past: &Past) {
    if past.drives.is_empty() {
        return;
    }
    let row = strip(ui, 36.0);
    let p = ui.painter();
    let y = row.center().y + 4.0;
    let f = || font(14.0, Regular);
    let mut x = row.left() + 16.0;
    x += text(p, pos2(x, y), Side::Left, "지금 남은 공간", f(), DIM) + 16.0;
    for d in &past.drives {
        let s = format!("{} {}", d.name, ask::room(d.free));
        if x + num_width(p, &s, &f()) > row.right() {
            break;
        }
        x += num(p, pos2(x, y), Side::Left, &s, f(), if d.low() { HOT } else { INK }) + 18.0;
    }
}

fn heading(ui: &mut Ui, s: &str) -> Rect {
    let rect = strip(ui, 36.0);
    text(ui.painter(), rect.left_center(), Side::Left, s, font(18.0, Bold), INK);
    rect
}

/// 자리를 비웠다 돌아왔으면 그동안의 일을, 아니면 하루 동안의 일을 보여 준다.
fn happenings(ui: &mut Ui, past: &Past, s: &mut Settings, v: &mut View) {
    egui::Frame::new().fill(SOFT).corner_radius(14).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
        let title = match &past.unseen {
            Some(a) => format!("자리를 비운 {} 동안", length(a.secs)),
            None => "있었던 일".to_owned(),
        };
        let rect = heading(ui, &title);
        match &past.unseen {
            Some(a) => {
                right(ui, rect, |ui| {
                    if chip(ui, "확인", true).clicked() {
                        s.seen = a.end;
                    }
                });
                events(ui, &a.events, "이 시간에는 평소와 다른 일이 없었습니다.", past, v);
                busiest(ui, a);
            }
            None => {
                text(ui.painter(), rect.right_center(), Side::Right, "최근 24시간", font(14.0, Regular), DIM);
                events(ui, &past.events, "평소와 다른 일이 없었습니다.", past, v);
            }
        }
    });
    ui.add_space(20.0);
}

fn busiest(ui: &mut Ui, a: &Away) {
    if a.top.is_empty() {
        return;
    }
    let names = a.top.iter().map(|(k, cpu)| format!("{} 평균 {}", k.title(), ask::pct(*cpu)));
    let line = format!("CPU를 많이 쓴 것: {}", names.collect::<Vec<_>>().join(", "));
    let rect = strip(ui, 34.0);
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
    fit(ui.painter(), rect.left_center(), Side::Left, &line, font(14.0, Regular), DIM, rect.width());
}

fn events(ui: &mut Ui, all: &[Event], none: &str, past: &Past, v: &mut View) {
    if all.is_empty() {
        let none = if past.usual.is_none() {
            "평소를 배우는 중입니다. 기록이 한 시간 쌓이면 평소와 다른 일을 알려 줍니다."
        } else {
            none
        };
        let rect = strip(ui, 34.0);
        fit(ui.painter(), rect.left_center(), Side::Left, none, font(15.0, Regular), DIM, rect.width());
        return;
    }
    let count = if v.more_events { all.len() } else { FEW_EVENTS };
    for e in all.iter().take(count) {
        let said = format!("{}{}", ask::what(e), ask::most(e));
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
        r.widget_info(|| WidgetInfo::labeled(Role::Button, true, &said));
        let p = ui.painter();
        p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
        let y = rect.center().y;
        let when = match e.end {
            Some(end) if end == e.start => ask::clock(e.start),
            Some(end) => format!("{}~{}", ask::clock(e.start), ask::clock(end)),
            None => format!("{}부터", ask::clock(e.start)),
        };
        fit(p, pos2(rect.left(), y), Side::Left, &when, font(14.0, Regular), DIM, 168.0);
        let mut x = rect.right();
        if e.end.is_none() {
            x -= text(p, pos2(x, y), Side::Right, "계속되는 중", font(14.0, Medium), HOT) + 12.0;
        }
        let from = rect.left() + 180.0;
        let color = if r.hovered() { INK } else { Color32::from_rgb(222, 225, 229) };
        fit(p, pos2(from, y), Side::Left, &said, font(15.0, Regular), color, x - from);
        if r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(&said).clicked() {
            jump(v, e);
        }
    }
    if all.len() > FEW_EVENTS {
        let label =
            if v.more_events { "줄이기".to_owned() } else { format!("{}건 더 보기", all.len() - FEW_EVENTS) };
        if chip(ui, &label, false).clicked() {
            v.more_events = !v.more_events;
        }
    }
}

/// 그 일이 있던 때로 옮기고 해당 줄을 연다.
fn jump(v: &mut View, e: &Event) {
    v.at = e.end.map(|end| (e.start + end) / 2);
    v.open = e.item.clone();
    v.tab = Tab::All;
    v.reveal = true;
    let ago = v.at.map_or(0, |t| moonlet::store::now() - t);
    if let Some((span, _)) = SPANS.iter().find(|(s, _)| *s > ago).filter(|(s, _)| *s > v.span) {
        v.span = *span;
    }
}

fn chart(ui: &mut Ui, past: &Past, v: &mut View, now: i64) {
    let head = heading(ui, "시간 그래프");
    right(ui, head, |ui| {
        for (span, name) in SPANS.iter().rev() {
            if chip(ui, name, v.span == *span).clicked() {
                v.span = *span;
                v.at = v.at.filter(|t| *t >= now - span);
            }
            ui.add_space(4.0);
        }
    });
    ui.add_space(4.0);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0), Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, "볼 시각 고르기"));
    let from = now - v.span;
    let x_of = |t: i64| rect.left() + ((t - from) as f32 / v.span as f32).clamp(0.0, 1.0) * rect.width();
    let t_of = |x: f32| from + (((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * v.span as f32) as i64;

    let p = ui.painter_at(rect);
    for (a, b) in &past.away {
        zone(&p, rect, (x_of(*a), x_of(*b)), Color32::from_rgb(30, 32, 36), "자리 비움");
    }
    for (a, b) in gap_after(&past.points, now) {
        zone(&p, rect, (x_of(a), x_of(b)), Color32::from_rgb(40, 38, 36), "기록 없음");
    }
    for q in 1..4 {
        let y = rect.top() + rect.height() * q as f32 / 4.0;
        p.hline(rect.x_range(), y, Stroke::new(1.0, LINE));
    }
    curve(&p, rect, &past.points, (from, now), 100.0, |q| q.mem, Stroke::new(2.0, MEM));
    curve(&p, rect, &past.points, (from, now), 100.0, |q| q.cpu, Stroke::new(2.0, INK));

    if let Some(at) = r.interact_pointer_pos().filter(|_| r.clicked() || r.dragged()) {
        let t = t_of(at.x);
        // 오른쪽 끝은 지금이다.
        v.at = (rect.right() - at.x > 4.0).then_some(t);
    }
    let r = r.on_hover_cursor(CursorIcon::Crosshair);
    if let Some(at) = r.hover_pos().filter(|_| !r.dragged()) {
        p.vline(at.x, rect.y_range(), Stroke::new(1.0, DIM));
        tag(&p, rect, at.x, &ask::clock(t_of(at.x)), DIM);
    }
    if let Some(t) = v.at {
        p.vline(x_of(t), rect.y_range(), Stroke::new(2.0, INK));
        tag(&p, rect, x_of(t), &ask::clock(t), INK);
    }

    let axis = strip(ui, 26.0);
    let p = ui.painter();
    let f = || font(13.0, Regular);
    text(p, axis.left_center(), Side::Left, &ask::clock(from), f(), DIM);
    text(p, axis.right_center(), Side::Right, "지금", f(), DIM);
    let mut x = axis.center().x - 60.0;
    for (name, color) in [("CPU", INK), ("메모리", MEM)] {
        p.rect_filled(Rect::from_center_size(pos2(x + 8.0, axis.center().y), vec2(16.0, 4.0)), 2.0, color);
        x += 24.0 + text(p, pos2(x + 22.0, axis.center().y), Side::Left, name, f(), DIM) + 14.0;
    }
    ui.add_space(20.0);
}

fn zone(p: &egui::Painter, rect: Rect, x: (f32, f32), color: Color32, name: &str) {
    let z = Rect::from_x_y_ranges(x.0..=x.1, rect.y_range());
    if z.width() < 1.0 {
        return;
    }
    p.rect_filled(z, 0.0, color);
    let f = font(12.0, Regular);
    if z.width() > wide(p, name, &f) + 12.0 {
        text(p, pos2(z.left() + 6.0, z.bottom() - 11.0), Side::Left, name, f, DIM);
    }
}

/// 세로선 옆의 시각. 오른쪽 끝에서는 선의 왼쪽에 쓴다.
fn tag(p: &egui::Painter, rect: Rect, x: f32, s: &str, color: Color32) {
    let f = font(13.0, Medium);
    let w = wide(p, s, &f) + 12.0;
    let l = if x + w + 4.0 > rect.right() { x - w - 4.0 } else { x + 4.0 };
    let back = Rect::from_min_size(pos2(l, rect.top() + 4.0), vec2(w, 22.0));
    p.rect_filled(back, 6.0, BACK);
    text(p, back.center(), Side::Center, s, f, color);
}

fn section(k: &Key) -> &str {
    match k.kind {
        _ if !k.place.is_empty() => &k.place,
        Kind::App => "앱",
        Kind::System => "시스템",
        Kind::Agent => "클로드 세션",
        Kind::Docker => "도커",
        Kind::Dev => "그 밖의 개발 작업",
    }
}

/// 평소의 몇 배인가. 평소와 다르지 않으면 0이다.
fn over(r: &Row) -> f64 {
    let Some(b) = &r.usual else { return 0.0 };
    let times = |v: f64, hi: f64| v / hi.max(0.1);
    let of = |w| match w {
        What::Cpu => times(r.usage.cpu, b.cpu.hi),
        What::Memory => times(mb(r.usage.mem), b.mem.hi),
        What::Net => times(r.usage.net, b.net.hi),
        What::Io => times(r.usage.io, b.io.hi),
        _ => 0.0,
    };
    detect::odd(&r.usage, b).into_iter().map(of).fold(0.0, f64::max)
}

/// 이름, PID, 포트 가운데 하나라도 맞는가.
fn matches(r: &Row, search: &str) -> bool {
    let s = search.trim().to_lowercase();
    if s.is_empty() || r.usage.key.title().to_lowercase().contains(&s) {
        return true;
    }
    let number = s.parse::<u32>().ok();
    number.is_some_and(|n| r.more.ports.iter().any(|p| u32::from(*p) == n) || r.procs.iter().any(|c| c.id.pid == n))
        || r.procs.iter().any(|c| c.name.to_lowercase().contains(&s))
}

fn list(ui: &mut Ui, data: &Data, v: &mut View, frame: Option<&Frame>, now: i64, act: &mut Option<Act>) {
    let past = data.past.as_ref();
    let title = v.at.map_or_else(|| "지금 쓰는 것".to_owned(), |t| format!("{}에 쓰던 것", ask::clock(t)));
    let head = heading(ui, &title);
    // 지난 시각의 값이 오기 전에는 줄의 자리가 정해지지 않는다.
    let ready = v.at.is_none() || past.at.as_ref().map(|(t, _)| *t) == v.at;
    let has = |k: &Key| frame.is_some_and(|f| f.rows.iter().any(|r| r.usage.key == *k));
    if v.reveal && ready && !v.open.as_ref().is_some_and(has) {
        ui.scroll_to_rect(head, Some(Align::TOP));
        v.reveal = false;
    }
    right(ui, head, |ui| {
        let band = ui.max_rect();
        let w = text(ui.painter(), band.right_center(), Side::Right, "평소 범위", font(14.0, Regular), DIM);
        let x = band.right() - w - 16.0;
        ui.painter().rect_filled(Rect::from_center_size(pos2(x, band.center().y), vec2(16.0, 12.0)), 2.0, BAND);
    });
    let row = strip(ui, 40.0);
    left(ui, row, |ui| {
        for (tab, name) in [
            (Tab::All, "전체"),
            (Tab::Dev, "개발 작업"),
            (Tab::Quiet, "쉬는 작업"),
            (Tab::Docker, "도커"),
            (Tab::App, "앱"),
        ] {
            if chip(ui, name, v.tab == tab).clicked() {
                v.tab = tab;
            }
            ui.add_space(4.0);
        }
    });
    let area = Rect::from_min_max(pos2((row.right() - 250.0).max(row.left() + 380.0), row.top()), row.max);
    search(ui, area.shrink2(vec2(0.0, 4.0)), &mut v.search);
    let row = strip(ui, 40.0);
    left(ui, row, |ui| {
        for (sort, name) in [
            (Sort::Odd, "평소보다 늘어난 순"),
            (Sort::Cpu, "CPU순"),
            (Sort::Mem, "메모리순"),
            (Sort::Gpu, "GPU순"),
            (Sort::Io, "읽고 쓰기순"),
        ] {
            if chip(ui, name, v.sort == sort).clicked() {
                v.sort = sort;
            }
            ui.add_space(4.0);
        }
    });

    let empty = |ui: &mut Ui, s: &str| {
        let rect = strip(ui, 60.0);
        fit(ui.painter(), rect.left_center() + vec2(8.0, 0.0), Side::Left, s, font(15.0, Regular), DIM, rect.width());
    };
    let Some(frame) = frame else {
        let s = if v.at.is_some() {
            "이 시각에는 기록이 없습니다. PC가 절전 상태였거나 Moonlet이 꺼져 있었습니다."
        } else {
            "값을 읽는 중입니다."
        };
        return empty(ui, s);
    };
    let mut rows: Vec<&Row> = frame
        .rows
        .iter()
        .filter(|r| match v.tab {
            Tab::All => true,
            Tab::Dev => matches!(r.usage.key.kind, Kind::Dev | Kind::Agent),
            Tab::Docker => r.usage.key.kind == Kind::Docker,
            Tab::App => matches!(r.usage.key.kind, Kind::App | Kind::System),
            Tab::Quiet => ask::resting(&r.more, now).is_some(),
        })
        .filter(|r| matches(r, &v.search))
        .collect();
    let rank = |r: &Row| match v.sort {
        Sort::Odd => over(r) * 1e7 + mb(r.usage.mem),
        Sort::Cpu => r.usage.cpu * 1e4 + mb(r.usage.mem) / 1e3,
        Sort::Mem => mb(r.usage.mem),
        Sort::Gpu => r.usage.gpu * 1e6 + mb(r.usage.vram),
        Sort::Io => r.usage.io,
    };
    rows.sort_by(|a, b| rank(b).total_cmp(&rank(a)));
    let by = Some((v.tab, v.sort, v.at, v.search.clone()));
    let hold = v.open.is_some() && v.order.by == by;
    if hold {
        let places: HashMap<&Key, usize> = v.order.rows.iter().zip(0..).collect();
        rows.sort_by_key(|r| places.get(&r.usage.key).copied().unwrap_or(usize::MAX));
    }
    if rows.is_empty() {
        let s = match v.tab {
            _ if !v.search.trim().is_empty() => "찾는 것이 없습니다. 이름, PID, 포트 번호로 찾을 수 있습니다.",
            Tab::Quiet if v.at.is_some() => "쉬는 작업은 지금 것만 볼 수 있습니다.",
            Tab::Quiet => "한 시간 넘게 쉬는 개발 작업이 없습니다.",
            Tab::Docker if !past.docker && v.at.is_none() => "도커가 꺼져 있습니다.",
            Tab::Docker => "실행 중인 컨테이너가 없습니다.",
            _ => "실행 중인 것이 없습니다.",
        };
        return empty(ui, s);
    }
    let scale = Scale {
        cpu: rows.iter().map(|r| r.usage.cpu).fold(30.0, f64::max),
        mem: rows.iter().map(|r| mb(r.usage.mem)).fold(2048.0, f64::max),
        ready,
        sort: v.sort,
        now,
    };

    let mut names: Vec<&str> = Vec::new();
    for r in &rows {
        let n = section(&r.usage.key);
        if !names.contains(&n) {
            names.push(n);
        }
    }
    // 개발 작업이 아닌 것은 아래에 둔다. 다만 평소와 다른 것이 있으면 먼저 보인다.
    names.sort_by_key(|n| {
        let odd = v.sort == Sort::Odd && rows.iter().any(|r| section(&r.usage.key) == *n && over(r) > 0.0);
        if odd { 0 } else { [bank::PLACE, "앱", "시스템"].iter().position(|x| x == n).map_or(1, |i| i + 2) }
    });
    if hold {
        names.sort_by_key(|n| v.order.names.iter().position(|x| x == n).unwrap_or(usize::MAX));
    }
    v.order = Order {
        by,
        rows: rows.iter().map(|r| r.usage.key.clone()).collect(),
        names: names.iter().map(|n| (*n).to_owned()).collect(),
    };
    for name in names {
        let mine: Vec<&Row> = rows.iter().copied().filter(|r| section(&r.usage.key) == name).collect();
        group(ui, name, &mine, &scale, data, v, act);
    }
    if v.tab == Tab::All && v.search.trim().is_empty() {
        let mem: u64 = frame.rows.iter().map(|r| r.usage.mem).sum();
        let mem = ask::gb(mb(frame.totals.mem_used.saturating_sub(mem)));
        let cpu = frame.totals.cpu - frame.rows.iter().map(|r| r.usage.cpu).sum::<f64>();
        let mut left = vec![format!("프로세스에 속하지 않는 메모리(커널, 공유, 드라이버): {mem}")];
        if cpu >= 1.0 {
            left.push(format!("나누지 못한 CPU(금방 켜졌다 꺼진 프로그램 등): {}", ask::pct(cpu)));
        }
        if frame.totals.commit_total > 0 {
            let gb = |b: u64| mb(b) / 1024.0;
            left.push(format!(
                "프로그램들이 예약한 메모리: {:.0} / {:.0}GB(한도가 차면 새 프로그램이 실패합니다)",
                gb(frame.totals.commit_used),
                gb(frame.totals.commit_total)
            ));
        }
        ui.add_space(12.0);
        for s in left {
            let rect = strip(ui, 24.0);
            let at = rect.left_center() + vec2(8.0, 0.0);
            fit(ui.painter(), at, Side::Left, &s, font(14.0, Regular), DIM, rect.width());
        }
        ui.add_space(4.0);
    }
}

fn search(ui: &mut Ui, rect: Rect, s: &mut String) {
    ui.painter().rect_filled(rect, 9.0, SOFT);
    let edit = egui::TextEdit::singleline(s)
        .hint_text(egui::RichText::new("이름, PID, 포트로 찾기").color(DIM))
        .font(font(14.0, Regular))
        .frame(egui::Frame::NONE)
        .desired_width(f32::INFINITY);
    let inner = rect.shrink2(vec2(12.0, 0.0));
    left(ui, inner, |ui| {
        let r = ui.add(edit);
        r.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "찾기"));
    });
}

/// 목록 전체가 함께 쓰는 것.
struct Scale {
    /// 막대의 끝 값.
    cpu: f64,
    mem: f64,
    /// 고른 시각의 값이 맞는가.
    ready: bool,
    sort: Sort,
    now: i64,
}

/// 이름, CPU, 메모리 세 칸.
fn columns(rect: Rect) -> [Rect; 3] {
    let gap = 22.0;
    let w = (rect.width() - gap * 2.0) / 3.5;
    let at = |x: f32, w: f32| Rect::from_min_size(pos2(rect.left() + x, rect.top()), vec2(w, rect.height()));
    [at(0.0, w * 1.5), at(w * 1.5 + gap, w), at(w * 2.5 + gap * 2.0, w)]
}

fn group(ui: &mut Ui, name: &str, rows: &[&Row], scale: &Scale, data: &Data, v: &mut View, act: &mut Option<Act>) {
    ui.add_space(14.0);
    let head = strip(ui, 32.0).shrink2(vec2(8.0, 0.0));
    let [a, b, c] = columns(head);
    let p = ui.painter();
    let cpu: f64 = rows.iter().map(|r| r.usage.cpu).sum();
    let mem: u64 = rows.iter().map(|r| r.usage.mem).sum();
    fit(p, a.left_center(), Side::Left, name, font(16.0, Bold), INK, a.width());
    num(p, b.left_center(), Side::Left, &format!("CPU {}", ask::pct(cpu)), font(14.0, Regular), DIM);
    num(p, c.left_center(), Side::Left, &format!("메모리 {}", ask::gb(mb(mem))), font(14.0, Regular), DIM);

    let all = v.more_rows.contains(name);
    // 열어 둔 줄은 순서가 밀려도 사라지지 않게 한다.
    let shown = |i: usize, r: &Row| all || i < FEW_ROWS || v.open.as_ref() == Some(&r.usage.key);
    let visible: Vec<&Row> = rows.iter().enumerate().filter(|(i, r)| shown(*i, r)).map(|(_, r)| *r).collect();
    for r in visible {
        line(ui, r, scale, v);
        if v.open.as_ref() == Some(&r.usage.key) {
            detail(ui, r, data, v, scale.now, act);
        }
    }
    if rows.len() > FEW_ROWS {
        let label = if all { "줄이기".to_owned() } else { format!("{}개 더 보기", rows.len() - FEW_ROWS) };
        if chip(ui, &label, false).clicked() && !v.more_rows.remove(name) {
            v.more_rows.insert(name.to_owned());
        }
    }
}

fn about(r: &Row, scale: &Scale) -> String {
    let u = &r.usage;
    let rate = |v: f64| format!("{}/s", ask::size(v));
    let mut out = match u.key.kind {
        Kind::Docker => format!("컨테이너, 네트워크 {}", rate(u.net)),
        _ => format!("프로세스 {}개", u.procs),
    };
    if ask::uses_gpu(u) || scale.sort == Sort::Gpu && u.key.kind != Kind::Docker {
        out += &format!(", GPU {} {}", ask::pct(u.gpu), ask::gb(mb(u.vram)));
    }
    if u.io >= ask::BUSY_IO || scale.sort == Sort::Io {
        out += &format!(", 읽고 쓰기 {}", rate(u.io));
    }
    if slowed(r) {
        out += ", 우선순위 낮춤";
    }
    // 앱이 여는 포트는 많고 뜻이 없어 열어 봐야 나온다.
    if matches!(u.key.kind, Kind::Dev | Kind::Docker) && !r.more.ports.is_empty() {
        out += &format!(", {}", ask::ports(&r.more.ports));
    }
    if let Some(s) = ask::resting(&r.more, scale.now) {
        out += &format!(", {}째 쉬는 중", ask::long(s));
    }
    out
}

fn line(ui: &mut Ui, r: &Row, scale: &Scale, v: &mut View) {
    let open = v.open.as_ref() == Some(&r.usage.key);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, open, r.usage.key.title()));
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(rect, 8.0, SOFT);
    }
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
    let [a, b, c] = columns(rect.shrink2(vec2(8.0, 0.0)));
    fit(p, pos2(a.left(), a.top() + 20.0), Side::Left, &r.usage.key.name, font(15.0, Medium), INK, a.width());
    fit(p, pos2(a.left(), a.top() + 39.0), Side::Left, &about(r, scale), font(13.0, Regular), DIM, a.width());
    let odd = r.usual.as_ref().map(|b| detect::odd(&r.usage, b)).unwrap_or_default();
    let u = r.usual.as_ref();
    let cpu = Cell {
        value: r.usage.cpu,
        usual: u.map(|b| b.cpu),
        max: scale.cpu,
        odd: odd.contains(&What::Cpu),
        show: ask::pct,
        color: INK,
    };
    cell(p, b, &cpu);
    let mem = Cell {
        value: mb(r.usage.mem),
        usual: u.map(|b| b.mem),
        max: scale.mem,
        odd: odd.contains(&What::Memory),
        show: ask::gb,
        color: MEM,
    };
    cell(p, c, &mem);
    if open && scale.ready && std::mem::take(&mut v.reveal) {
        resp.scroll_to_me(Some(Align::Center));
    }
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        v.open = (!open).then(|| r.usage.key.clone());
        v.confirm = None;
    }
}

struct Cell {
    value: f64,
    usual: Option<moonlet::store::Range>,
    max: f64,
    odd: bool,
    show: fn(f64) -> String,
    color: Color32,
}

fn cell(p: &egui::Painter, rect: Rect, c: &Cell) {
    let y = rect.top() + 20.0;
    let color = if c.odd { HOT } else { INK };
    let w = num(p, pos2(rect.left(), y), Side::Left, &(c.show)(c.value), font(15.0, Medium), color);
    if let Some(u) = c.usual.filter(|_| c.odd) {
        let s = format!("평소 {}~{}", (c.show)(u.lo), (c.show)(u.hi));
        fit(p, pos2(rect.left() + w + 8.0, y), Side::Left, &s, font(13.0, Regular), DIM, rect.width() - w - 8.0);
    }
    let y = rect.top() + 39.0;
    let x = |v: f64| rect.left() + (v / c.max).clamp(0.0, 1.0) as f32 * rect.width();
    if let Some(u) = c.usual {
        let to = x(u.hi).max(x(u.lo) + 3.0);
        p.rect_filled(Rect::from_x_y_ranges(x(u.lo)..=to, y - 6.0..=y + 6.0), 3.0, BAND);
    }
    let bar = Rect::from_x_y_ranges(rect.left()..=x(c.value).max(rect.left() + 3.0), y - 2.0..=y + 2.0);
    p.rect_filled(bar, 2.0, if c.odd { HOT } else { c.color });
}

fn detail(ui: &mut Ui, r: &Row, data: &Data, v: &mut View, now: i64, act: &mut Option<Act>) {
    let past = data.past.as_ref();
    let key = &r.usage.key;
    egui::Frame::new().fill(SOFT).corner_radius(14).inner_margin(egui::Margin::symmetric(8, 12)).show(ui, |ui| {
        let since = now - v.span;
        let event = past.events.iter().find(|e| e.item.as_ref() == Some(key) && e.start >= since);
        let odd = r.usual.as_ref().map(|b| detect::odd(&r.usage, b)).unwrap_or_default();
        let is_cpu = odd.contains(&What::Cpu) || event.is_some_and(|e| e.what == What::Cpu);
        let said = match (event, &r.usual) {
            (Some(e), _) => format!("{} {}", ask::when(e), ask::what(e)),
            (None, Some(b)) => format!(
                "평소에는 CPU {}~{}, 메모리 {}~{}를 씁니다.{}",
                ask::pct(b.cpu.lo),
                ask::pct(b.cpu.hi),
                ask::gb(b.mem.lo),
                ask::gb(b.mem.hi),
                if b.borrowed { " 다른 worktree의 같은 작업을 기준으로 했습니다." } else { "" }
            ),
            (None, None) => "기록이 한 시간 쌓이면 평소와 비교해 드립니다.".into(),
        };
        let rect = strip(ui, 26.0);
        fit(ui.painter(), rect.left_center(), Side::Left, &said, font(14.0, Regular), INK, rect.width());
        let facts = ask::facts(&r.more, now);
        if !facts.is_empty() {
            let rect = strip(ui, 24.0);
            fit(ui.painter(), rect.left_center(), Side::Left, &facts, font(14.0, Regular), DIM, rect.width());
        }

        let points = past.detail.as_ref().filter(|(k, _)| k == key).map(|(_, p)| p.as_slice()).unwrap_or_default();
        let by: fn(&Point) -> f64 = if is_cpu { |q| q.cpu } else { |q| q.mem };
        let usual = r.usual.as_ref().map(|b| if is_cpu { b.cpu } else { b.mem });
        let top = points.iter().map(by).chain(usual.map(|u| u.hi)).fold(0.1, f64::max) * 1.15;
        let graph = strip(ui, 84.0);
        let p = ui.painter_at(graph);
        if let Some(u) = usual {
            let y = |v: f64| graph.bottom() - (v / top) as f32 * graph.height();
            p.rect_filled(Rect::from_x_y_ranges(graph.x_range(), y(u.hi)..=y(u.lo)), 0.0, BAND);
        }
        let color = if is_cpu { INK } else { MEM };
        curve(&p, graph, points, (since, now), top, by, Stroke::new(2.0, color));
        let axis = strip(ui, 24.0);
        let p = ui.painter();
        let show = if is_cpu { ask::pct } else { ask::gb };
        let label = format!("{}, 세로 끝 {}", if is_cpu { "CPU" } else { "메모리" }, show(top));
        text(p, axis.left_center(), Side::Left, &ask::clock(since), font(13.0, Regular), DIM);
        text(p, axis.center(), Side::Center, &label, font(13.0, Regular), DIM);
        text(p, axis.right_center(), Side::Right, "지금", font(13.0, Regular), DIM);
        children(ui, r, now);
        inside(ui, r, data, v);
        ending(ui, r, v, act);
    });
    ui.add_space(8.0);
}

fn children(ui: &mut Ui, r: &Row, now: i64) {
    let mut procs: Vec<_> = r.procs.iter().collect();
    procs.sort_by(|a, b| (b.cpu, b.mem).partial_cmp(&(a.cpu, a.mem)).unwrap_or(std::cmp::Ordering::Equal));
    for c in procs.iter().take(FEW_CHILDREN) {
        let rect = strip(ui, 30.0);
        let p = ui.painter();
        p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
        let [a, b, m] = columns(rect);
        let w = fit(p, a.left_center(), Side::Left, &c.name, font(14.0, Regular), INK, a.width() - 60.0);
        let mut said = vec![c.id.pid.to_string()];
        if !c.ports.is_empty() {
            said.push(ask::ports(&c.ports));
        }
        if c.gpu >= 1.0 || mb(c.vram) >= 100.0 {
            said.push(format!("GPU {} {}", ask::pct(c.gpu), ask::gb(mb(c.vram))));
        }
        if c.id.started() > 0 {
            said.push(format!("켜진 지 {}", ask::long(now - c.id.started())));
        }
        let at = a.left_center() + vec2(w + 8.0, 0.0);
        fit(p, at, Side::Left, &said.join(", "), font(13.0, Regular), DIM, a.width() - w - 8.0);
        num(p, b.left_center(), Side::Left, &ask::pct(c.cpu), font(14.0, Regular), INK);
        num(p, m.left_center(), Side::Left, &ask::gb(mb(c.mem)), font(14.0, Regular), INK);
    }
    if procs.len() > FEW_CHILDREN {
        let rect = strip(ui, 28.0);
        let s = format!("그 밖에 {}개", procs.len() - FEW_CHILDREN);
        text(ui.painter(), rect.left_center(), Side::Left, &s, font(13.0, Regular), DIM);
    }
}

/// 컨테이너 안의 프로세스.
fn inside(ui: &mut Ui, r: &Row, data: &Data, v: &View) {
    if r.usage.key.kind != Kind::Docker || v.at.is_some() {
        return;
    }
    let say = |ui: &mut Ui, s: &str| {
        let rect = strip(ui, 30.0);
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
        fit(ui.painter(), rect.left_center(), Side::Left, s, font(13.0, Regular), DIM, rect.width());
    };
    let all = match data.inside.as_deref().filter(|(k, _)| *k == r.usage.key) {
        Some((_, Some(all))) => all,
        Some((_, None)) => return say(ui, "컨테이너 안의 프로세스를 읽지 못했습니다."),
        None => return say(ui, "컨테이너 안의 프로세스를 읽는 중입니다."),
    };
    say(ui, "컨테이너 안의 프로세스. 함께 쓰는 메모리를 겹쳐 세어 합계는 위의 값보다 클 수 있습니다.");
    for c in all.iter().take(FEW_CHILDREN) {
        let rect = strip(ui, 30.0);
        let p = ui.painter();
        p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
        let [a, _, m] = columns(rect);
        fit(p, a.left_center(), Side::Left, &c.name, font(14.0, Regular), INK, a.width());
        num(p, m.left_center(), Side::Left, &ask::gb(mb(c.mem)), font(14.0, Regular), INK);
    }
    if all.len() > FEW_CHILDREN {
        say(ui, &format!("그 밖에 {}개", all.len() - FEW_CHILDREN));
    }
}

/// 보통(8)인 것이 없고 한 단계 낮은(6) 것이 있으면 우리가 낮춘 것으로 본다.
fn slowed(r: &Row) -> bool {
    r.procs.iter().any(|c| c.priority == 6) && r.procs.iter().all(|c| c.priority != 8)
}

/// 여러 세션이 한데 묶인 클로드와 Windows에는 종료 단추를 두지 않는다.
fn can_end(r: &Row) -> bool {
    matches!(r.usage.key.kind, Kind::Dev | Kind::App) && !r.procs.is_empty() && r.usage.key.name != "claude"
}

fn ending(ui: &mut Ui, r: &Row, v: &mut View, act: &mut Option<Act>) {
    let stop = !r.more.containers.is_empty();
    if !(can_end(r) || stop) || v.at.is_some() {
        return;
    }
    let asking = v.confirm.as_ref() == Some(&r.usage.key);
    let row = strip(ui, 44.0);
    left(ui, row.with_min_y(row.top() + 8.0), |ui| {
        if !asking {
            if chip(ui, if stop { "컨테이너 멈추기" } else { "종료" }, true).clicked() {
                v.confirm = Some(r.usage.key.clone());
            }
            if !stop {
                ui.add_space(8.0);
                let slow = slowed(r);
                let name = if slow { "우선순위 되돌리기" } else { "우선순위 낮추기" };
                let help = "다른 프로그램이 바쁠 때 CPU를 양보하게 합니다. 끄지 않고 언제든 되돌릴 수 있습니다.";
                if chip(ui, name, true).on_hover_text(help).clicked() {
                    *act = Some(Act::Slow(r.procs.iter().map(|c| c.id).collect(), !slow));
                }
            }
            return;
        }
        let s = if stop {
            "이 컨테이너를 쓰는 서버의 연결이 끊깁니다. 컨테이너와 데이터는 지우지 않습니다.".to_owned()
        } else {
            format!("프로세스 {}개를 강제로 끝냅니다. 저장하지 않은 내용은 사라집니다.", r.procs.len())
        };
        if chip(ui, if stop { "멈추기" } else { "강제 종료" }, true).clicked() {
            *act = Some(if stop {
                Act::Stop(r.usage.key.title(), r.more.containers.clone())
            } else {
                Act::End(r.procs.iter().map(|c| c.id).collect())
            });
            v.confirm = None;
        }
        ui.add_space(4.0);
        if chip(ui, "취소", false).clicked() {
            v.confirm = None;
        }
        let at = ui.max_rect().left_center() + vec2(150.0, 0.0);
        fit(ui.painter(), at, Side::Left, &s, font(14.0, Regular), HOT, ui.max_rect().width() - 160.0);
    });
}

fn length(secs: i64) -> String {
    let m = secs / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m}분"),
        (h, 0) => format!("{h}시간"),
        (h, m) => format!("{h}시간 {m}분"),
    }
}

/// 테두리가 없는 창이라 가장자리를 끌어 크기를 바꾸는 것도 직접 한다.
fn edges(ui: &mut Ui, rect: Rect) {
    use egui::ResizeDirection as D;
    let w = 6.0;
    let corner = |c: egui::Pos2| Rect::from_center_size(c, vec2(w * 3.0, w * 3.0));
    let all = [
        (Rect::from_min_max(rect.left_top(), rect.left_bottom() + vec2(w, 0.0)), D::West, CursorIcon::ResizeWest),
        (Rect::from_min_max(rect.right_top() - vec2(w, 0.0), rect.right_bottom()), D::East, CursorIcon::ResizeEast),
        (Rect::from_min_max(rect.left_top(), rect.right_top() + vec2(0.0, w)), D::North, CursorIcon::ResizeNorth),
        (Rect::from_min_max(rect.left_bottom() - vec2(0.0, w), rect.right_bottom()), D::South, CursorIcon::ResizeSouth),
        (corner(rect.left_top()), D::NorthWest, CursorIcon::ResizeNorthWest),
        (corner(rect.right_top()), D::NorthEast, CursorIcon::ResizeNorthEast),
        (corner(rect.left_bottom()), D::SouthWest, CursorIcon::ResizeSouthWest),
        (corner(rect.right_bottom()), D::SouthEast, CursorIcon::ResizeSouthEast),
    ];
    for (i, (area, dir, cursor)) in all.into_iter().enumerate() {
        let r = ui.interact(area, ui.scope_id().with(("edge", i)), Sense::drag()).on_hover_cursor(cursor);
        if r.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(dir));
        }
    }
}
