//! 펼친 창. 탭마다 한 가지 물음에 답한다.
//!
//! - 지금: 무엇이 많이 쓰는가
//! - 지난 일: 언제 무엇이 평소와 달랐는가
//! - 개발: 켜 둔 서버와 컨테이너가 얼마나 쓰는가
//! - 전체: 이름이나 포트로 찾기

mod all;
mod dev;
mod now;
mod past;
mod side;

use std::collections::HashSet;

use eframe::egui::{
    self, Align, CursorIcon, Key as Press, Layout, Modifiers, Rect, ScrollArea, Sense, Ui, UiBuilder, ViewportCommand,
    WidgetInfo, pos2, vec2,
};
use moonlet::group::{Key, Usage};
use moonlet::sample::ProcId;
use moonlet::store::mb;

use crate::feed::{DAY, Data, Open, Period, Want};
use crate::icon::{Icon, icon};
use crate::settings::{Lens, Metric, Settings, Shape};
use crate::theme::*;
use crate::unit::Unit;

const SIDE: f32 = 22.0;
/// 탭이 있는 윗막대의 높이.
const BAR: f32 = 48.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tab {
    Now,
    Past,
    Dev,
    All,
}

impl Tab {
    /// 이보다 작은 창에서는 줄이지 않고 스크롤한다.
    fn least(self) -> egui::Vec2 {
        match self {
            Tab::Now => vec2(480.0, 540.0),
            Tab::Past => vec2(700.0, 400.0),
            Tab::Dev => vec2(260.0, 200.0),
            Tab::All => vec2(460.0, 240.0),
        }
    }
}

const TABS: [(Tab, &str); 4] = [(Tab::Now, "지금"), (Tab::Past, "지난 일"), (Tab::Dev, "개발"), (Tab::All, "전체")];

/// 무엇을 기준으로 보는가.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum By {
    Cpu,
    Mem,
    Gpu,
    Io,
}

impl By {
    /// 메모리는 MB다.
    pub fn of(self, u: &Usage) -> f64 {
        match self {
            By::Cpu => u.cpu,
            By::Mem => mb(u.mem),
            By::Gpu => u.gpu,
            By::Io => u.io,
        }
    }
}

pub enum Act {
    Collapse,
    End(Vec<ProcId>),
    /// 우선순위를 낮추거나(`true`) 되돌린다.
    Slow(Vec<ProcId>, bool),
    /// 이름과 컨테이너 ID.
    Stop(String, Vec<String>),
    /// 이 PC의 포트를 브라우저로 연다.
    Browse(u16),
}

pub struct View {
    pub tab: Tab,
    /// 「지금」의 지도가 나타내는 것.
    pub by: By,
    pub period: Period,
    /// 「자리 비운 동안」이 가리키는 시간. 확인한 뒤에도 보는 동안에는 바뀌지 않는다.
    away: Option<(i64, i64)>,
    /// 지난 일의 그래프에서 고른 시각.
    pub at: Option<i64>,
    /// 지난 일에서 고른 것.
    pub lane: Option<Unit>,
    /// 고른 줄이 보이도록 한 번 스크롤한다.
    aim: bool,
    pub open: Option<Open>,
    /// 열어 둔 묶음에서 돌아갈 단위.
    back: Option<Unit>,
    /// 끌지 한 번 더 묻고 있다.
    confirm: bool,
    pub kind: all::Kinds,
    pub sort: By,
    pub search: String,
    order: all::Order,
    /// 「전체」에서 펼쳐 둔 단위.
    unfolded: HashSet<Unit>,
    map: now::Map,
    options: bool,
    /// 종료한 뒤의 결과나 단축키 안내.
    pub notice: Option<String>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            tab: Tab::Now,
            by: By::Cpu,
            period: Period::Last(DAY),
            away: None,
            at: None,
            lane: None,
            aim: false,
            open: None,
            back: None,
            confirm: false,
            kind: all::Kinds::All,
            sort: By::Cpu,
            search: String::new(),
            order: all::Order::default(),
            unfolded: HashSet::new(),
            map: now::Map::default(),
            options: false,
            notice: None,
        }
    }
}

impl View {
    /// 접었다 다시 열면 「지금」부터 보인다. 고른 기준과 정렬은 남긴다.
    pub fn closed(&self) -> Self {
        Self { by: self.by, sort: self.sort, ..Self::default() }
    }

    pub fn want(&self, big: bool, seen: i64) -> Want {
        let past = (self.tab == Tab::Past).then_some(self.period);
        Want { big, past, at: self.at.filter(|_| past.is_some()), open: self.open.clone(), seen }
    }

    /// 지난 하루의 기록에서 그것의 일을 보인다. `None`이면 모두 보인다.
    pub fn reveal(&mut self, unit: Option<Unit>) {
        self.open(None);
        self.tab = Tab::Past;
        self.period = Period::Last(DAY);
        self.at = None;
        self.aim = unit.is_some();
        self.lane = unit;
    }

    pub fn go(&mut self, tab: Tab, data: &Data, s: &mut Settings) {
        self.tab = tab;
        self.open(None);
        (self.at, self.lane) = (None, None);
        if tab != Tab::Past {
            return;
        }
        // 돌아와서 처음 열면 비운 동안의 일부터 보여 준다.
        if let Some(a) = data.past.unseen {
            s.seen = a.end;
            self.away = Some((a.start, a.end));
            self.period = Period::Away(a.start, a.end);
        }
    }

    fn open(&mut self, open: Option<Open>) {
        self.open = open;
        self.back = None;
        self.confirm = false;
    }

    /// 겹쳐 연 것부터 하나씩 닫는다. 닫을 것이 없으면 `false`다.
    fn close(&mut self) -> bool {
        if self.open.is_some() {
            self.open(None);
        } else if self.tab == Tab::All && !self.search.is_empty() {
            self.search.clear();
        } else if self.at.is_some() || self.lane.is_some() {
            (self.at, self.lane) = (None, None);
        } else {
            return false;
        }
        true
    }
}

pub fn ui(ui: &mut Ui, data: &Data, s: &mut Settings, v: &mut View) -> Option<Act> {
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 14.0, BACK);
    let mut act = None;
    // 닫을 것이 있으면 Esc가 창까지 접지 않게 한다.
    if ui.input(|i| i.key_pressed(Press::Escape)) && v.close() {
        ui.input_mut(|i| i.consume_key(Modifiers::NONE, Press::Escape));
    }
    bar(ui, data, s, v, &mut act);
    let margin = egui::Margin { left: SIDE as i8, right: SIDE as i8, top: 14, bottom: 0 };
    egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        if v.options {
            options(ui, s, v);
        }
        if let Some(n) = &v.notice {
            notice(ui, n);
        }
        if let Some(e) = &data.past.error {
            notice(ui, &format!("기록을 읽지 못했습니다: {e}"));
        } else if data.now.is_some() && !data.past.recording {
            notice(ui, "수집기가 멈춰 있어 기록이 쌓이지 않습니다. 지금 값은 이 창이 직접 읽은 것입니다.");
        }
    });
    let top = ui.min_rect().bottom().max(rect.top() + 62.0);
    let mut body = Rect::from_min_max(pos2(rect.left() + SIDE, top), rect.max - vec2(SIDE, 18.0));
    // 자리가 되면 옆 칸만큼 좁혀 가려지는 것이 없게 하고, 좁은 창에서는 그 위에 덮는다.
    let aside = rect.with_min_x(rect.right() - side::WIDTH).with_min_y(top);
    let over = body.width() - side::WIDTH < v.tab.least().x;
    if !over && side::shown(data, v) {
        body.max.x = aside.left() - GAP;
    }
    let need = body.size().max(v.tab.least());
    let mut show = |ui: &mut Ui, body: Rect| match v.tab {
        Tab::Now => now::ui(ui, body, data, s.lens, v),
        Tab::Past => past::ui(ui, body, data, v),
        Tab::Dev => dev::ui(ui, body, data, v, &mut act),
        Tab::All => all::ui(ui, body, data, s.lens, v),
    };
    if need == body.size() {
        show(&mut ui.new_child(UiBuilder::new().max_rect(body)), body);
    } else {
        let mut inner = ui.new_child(UiBuilder::new().max_rect(body));
        ScrollArea::both().auto_shrink(false).show(&mut inner, |ui| {
            let rect = ui.allocate_exact_size(need, Sense::hover()).0;
            show(ui, rect);
        });
    }
    side::ui(ui, aside, over, data, v, &mut act);
    edges(ui, rect);
    act
}

fn bar(ui: &mut Ui, data: &Data, s: &mut Settings, v: &mut View, act: &mut Option<Act>) {
    let rect = strip(ui, BAR);
    // 끌기만 받으면 단추를 누르는 순간 창 옮기기가 시작돼 단추가 눌리지 않는다.
    let drag = ui.interact(rect, ui.scope_id().with("bar"), Sense::click_and_drag());
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    let y = rect.center().y;
    let mut x = rect.left() + SIDE;
    x += text(ui.painter(), pos2(x, y), Side::Left, "Moonlet", font(16.0, Bold), INK) + 26.0;
    for (tab, name) in TABS {
        let w = wide(ui.painter(), name, &font(15.0, Bold)) + 32.0;
        let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(w, rect.height()));
        let r = press(ui, cell, name);
        let on = v.tab == tab;
        let p = ui.painter();
        text(p, cell.center(), Side::Center, name, font(15.0, Bold), if on || r.hovered() { INK } else { DIM });
        if on {
            let line = Rect::from_min_max(cell.left_bottom() + vec2(14.0, -3.0), cell.right_bottom() - vec2(14.0, 0.0));
            p.rect_filled(line, 1.5, INK);
        }
        // 자리를 비운 동안 평소와 다른 일이 있었고 아직 보지 않았다.
        if tab == Tab::Past && data.past.unseen.is_some_and(|a| a.count > 0) {
            p.circle_filled(cell.right_top() + vec2(-10.0, 17.0), 4.0, HOT);
        }
        if r.clicked() {
            v.go(tab, data, s);
        }
        x += w + 2.0;
    }
    let at = lens_at(ui, rect);
    if matches!(v.tab, Tab::Now | Tab::All) && at.x > x {
        lens(ui, at, s, v);
    }
    let mut spot = Rect::from_min_size(pos2(rect.right() - 48.0, y - 18.0), vec2(36.0, 36.0));
    for (which, name) in [(Icon::Fold, "작게 접기"), (Icon::Settings, "설정")] {
        let r = press(ui, spot, name).on_hover_text(name);
        let on = which == Icon::Settings && v.options;
        if on || r.hovered() || r.has_focus() {
            ui.painter().rect_filled(spot, 9.0, if on { BAND } else { SOFT });
        }
        icon(ui.painter(), spot.center(), 20.0, which, if on || r.hovered() { INK } else { DIM });
        if r.clicked() {
            match which {
                Icon::Settings => v.options = !v.options,
                _ => *act = Some(Act::Collapse),
            }
        }
        spot = spot.translate(vec2(-36.0, 0.0));
    }
}

/// 윗막대에서 묶는 방법을 고르는 단추의 자리.
fn lens_at(ui: &Ui, bar: Rect) -> egui::Pos2 {
    pos2(bar.right() - 96.0 - choose_width(ui, &Lens::ALL), bar.center().y - 17.0)
}

fn lens(ui: &mut Ui, at: egui::Pos2, s: &mut Settings, v: &mut View) {
    let old = s.lens;
    choose(ui, at, 34.0, &Lens::ALL, &mut s.lens);
    if s.lens != old {
        // 다르게 묶으면 열어 둔 것이 목록에 없을 수 있다.
        v.open(None);
    }
}

/// CPU 사용률. 1%가 안 되는 것도 0으로 뭉개지 않는다.
fn pct(v: f64) -> String {
    if (0.05..0.95).contains(&v) { format!("{v:.1}%") } else { format!("{v:.0}%") }
}

fn item(key: &Key) -> Option<Open> {
    Some(Open::Item(key.clone()))
}

fn say(p: &egui::Painter, rect: Rect, s: &str) {
    text(p, pos2(rect.center().x, rect.top() + 60.0), Side::Center, s, font(15.0, Regular), DIM);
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

fn options(ui: &mut Ui, s: &mut Settings, v: &mut View) {
    egui::Frame::new().fill(SOFT).corner_radius(14).inner_margin(egui::Margin::symmetric(16, 12)).show(ui, |ui| {
        let line = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            let rect = strip(ui, 38.0);
            text(ui.painter(), rect.left_center(), Side::Left, label, font(14.0, Regular), DIM);
            left(ui, rect.with_min_x(rect.left() + 110.0), |ui| add(ui));
        };
        // 창이 좁아 윗막대에 들어가지 않을 때도 고를 수 있게 한다.
        line(ui, "묶는 방법", &mut |ui| {
            for (which, name) in Lens::ALL {
                if chip(ui, name, s.lens == which).clicked() && s.lens != which {
                    s.lens = which;
                    v.open(None);
                }
                ui.add_space(4.0);
            }
        });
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
