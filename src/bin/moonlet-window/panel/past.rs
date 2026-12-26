//! 「지난 일」 탭. 같은 프로그램의 일을 한 줄에 모아 언제 그랬는지 보인다.

use std::collections::HashMap;

use eframe::egui::{
    Align, Color32, CursorIcon, Layout, Mesh, Painter, Rect, Role, ScrollArea, Sense, Stroke, Ui, UiBuilder,
    WidgetInfo, pos2, vec2,
};
use moonlet::ask;
use moonlet::store::{Event, What, mb};

use super::{View, pct, say};
use crate::feed::{Chart, DAY, Data, Mean, Period, Point};
use crate::icon::icon;
use crate::theme::*;
use crate::unit::{self, Unit};

/// 시간축이 시작하는 곳. 왼쪽에는 이름이 있다.
const NAMES: f32 = 182.0;
const PANE: f32 = 276.0;
const LANE: f32 = 36.0;
const AWAY: Color32 = Color32::from_rgb(40, 44, 49);
/// 이보다 짧은 일도 누를 수 있는 너비로 그린다.
const LEAST: f32 = 5.0;

/// 이름을 뺀, 무엇이 평소와 달랐는가.
pub fn said(e: &Event) -> String {
    let times = |least: f64| e.usual_hi.map(|h| e.peak / h.max(least)).filter(|t| *t >= 1.05);
    let many = |name: &str, t: f64| {
        if t < 10.0 { format!("{name} 평소의 {t:.1}배") } else { format!("{name} 평소의 {t:.0}배") }
    };
    match e.what {
        What::Cpu => times(0.5).map_or("CPU를 많이 씀".into(), |t| many("CPU", t)),
        What::Memory => times(1.0).map_or("메모리를 많이 씀".into(), |t| many("메모리", t)),
        What::Growing => "메모리가 계속 늘어남".into(),
        What::Net => "네트워크를 많이 씀".into(),
        What::Io => "디스크를 많이 씀".into(),
        What::Restarted => "컨테이너가 다시 시작됨".into(),
        What::Relaunched => "계속 꺼졌다 켜짐".into(),
        What::PcCpu => format!("CPU {:.0}%", e.peak),
        What::PcMemory => format!("메모리 {:.0}%", e.peak),
        What::Space => format!("{:.1}GB 남음", e.peak),
    }
}

/// 숫자와 원인.
fn more(e: &Event) -> String {
    match (e.what, e.usual_hi) {
        (What::Cpu, Some(h)) => format!("최고 {}, 평소 {} 아래", ask::pct(e.peak), ask::pct(h)),
        (What::Memory, Some(h)) => format!("최고 {}, 평소 {} 아래", ask::gb(e.peak), ask::gb(h)),
        (What::Growing, _) => format!("{}에서 {}까지", ask::gb(e.first), ask::gb(e.peak)),
        (What::Net | What::Io, _) => format!("최고 {}/s", ask::size(e.peak)),
        (What::Relaunched, _) => {
            let who = e.who.as_deref().unwrap_or("다른");
            format!(
                "{who} 프로그램을 켜는데, 켜지자마자 꺼져서 다시 켜기를 반복합니다. 1분에 많게는 {:.0}번입니다. \
                 멈추려면 이 프로그램을 다시 시작하거나 업데이트해 보세요.",
                e.peak
            )
        }
        (What::PcCpu | What::PcMemory, _) => e.who.as_ref().map(|w| format!("많이 쓴 것: {w}")).unwrap_or_default(),
        _ => String::new(),
    }
}

/// 한 단위의 일들. 오래 이어진 것이 앞에 온다.
struct Lane<'a> {
    unit: Unit,
    events: Vec<&'a Event>,
    secs: i64,
}

fn lanes(chart: &Chart) -> Vec<Lane<'_>> {
    let mut out: Vec<Lane<'_>> = Vec::new();
    for e in &chart.events {
        let unit = Unit::of_event(e);
        let secs = e.end.unwrap_or(chart.to).min(chart.to) - e.start.max(chart.from);
        match out.iter_mut().find(|l| l.unit == unit) {
            Some(l) => {
                l.events.push(e);
                l.secs += secs;
            }
            None => out.push(Lane { unit, events: vec![e], secs }),
        }
    }
    out.sort_by_key(|l| std::cmp::Reverse(l.secs));
    out
}

pub fn ui(ui: &mut Ui, rect: Rect, data: &Data, v: &mut View) {
    let mut all = Vec::new();
    if let Some((a, b)) = v.away.or(data.past.last_away) {
        all.push((Period::Away(a, b), "자리 비운 동안"));
    }
    all.extend([(Period::Last(3600), "1시간"), (Period::Last(6 * 3600), "6시간"), (Period::Last(DAY), "24시간")]);
    let old = v.period;
    choose(ui, rect.min, 38.0, &all, &mut v.period);
    if v.period != old {
        (v.at, v.lane) = (None, None);
    }
    let rect = rect.with_min_y(rect.top() + 38.0 + GAP);
    let Some(chart) = data.past.chart.as_deref() else {
        return say(ui.painter(), rect, "기록을 읽는 중입니다.");
    };
    let split = rect.right() - PANE;
    let time = Rect::from_min_max(pos2(rect.left() + NAMES, rect.top()), pos2(split - 20.0, rect.top() + 136.0));
    graph(ui, time, chart, v);
    let all = lanes(chart);
    let area = Rect::from_min_max(pos2(rect.left(), time.bottom() + 36.0), pos2(split - 20.0, rect.bottom()));
    if all.is_empty() {
        let s = if data.past.learned {
            "평소와 다른 일이 없었습니다."
        } else {
            "기록이 한 시간 쌓이면 평소와 다른 일을 알려 드립니다."
        };
        say(ui.painter(), area, s);
    }
    let mut inner = ui.new_child(UiBuilder::new().max_rect(area));
    ScrollArea::vertical().id_salt("lanes").auto_shrink(false).show(&mut inner, |ui| {
        for l in &all {
            lane(ui, l, chart, time, v);
        }
    });
    if let Some(at) = v.at {
        let x = place(chart, time, at);
        ui.painter().vline(x, time.y_range(), Stroke::new(2.0, INK));
        ui.painter().vline(x, area.y_range(), Stroke::new(2.0, INK));
    }
    pane(ui, rect.with_min_x(split), chart, &all, data, v);
}

fn place(chart: &Chart, time: Rect, t: i64) -> f32 {
    let part = (t - chart.from) as f32 / (chart.to - chart.from).max(1) as f32;
    time.left() + part.clamp(0.0, 1.0) * time.width()
}

fn graph(ui: &mut Ui, rect: Rect, chart: &Chart, v: &mut View) {
    let r = ui.interact(rect, ui.scope_id().with("time"), Sense::click_and_drag());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, "볼 시각 고르기"));
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 10.0, DEEP);
    for (a, b) in &chart.away {
        p.rect_filled(
            Rect::from_x_y_ranges(place(chart, rect, *a)..=place(chart, rect, *b), rect.y_range()),
            0.0,
            AWAY,
        );
    }
    let whole = (chart.from, chart.to);
    let draw = |by: fn(&Point) -> f64, color: Color32, alpha: f32| {
        under(&p, rect, &chart.points, whole, by, color.gamma_multiply(alpha));
        curve(&p, rect, &chart.points, whole, 100.0, by, Stroke::new(2.0, color));
    };
    draw(|q| q.mem, MEM, 0.2);
    draw(|q| q.cpu, INK, 0.3);

    let t_of = |x: f32| {
        chart.from + (((x - rect.left()) / rect.width()).clamp(0.0, 1.0) * (chart.to - chart.from) as f32) as i64
    };
    if r.clicked() || r.dragged() {
        // 키보드로 누르면 가운데부터 본다.
        let x = r.interact_pointer_pos().map_or(rect.center().x, |at| at.x);
        v.at = Some(t_of(x).min(chart.to - 1));
        v.lane = None;
    }
    let r = r.on_hover_cursor(CursorIcon::Crosshair);
    if let Some(at) = r.hover_pos() {
        p.vline(at.x, rect.y_range(), Stroke::new(1.0, DIM));
        r.on_hover_text_at_pointer(ask::clock(t_of(at.x)));
    }

    let p = ui.painter();
    for (i, (name, color)) in [("CPU", INK), ("메모리", MEM), ("자리 비움", BAND)].into_iter().enumerate() {
        let at = pos2(rect.left() - NAMES + 4.0, rect.center().y - 32.0 + 32.0 * i as f32);
        p.rect_filled(Rect::from_min_size(at - vec2(0.0, 5.0), vec2(20.0, 10.0)), 3.0, color);
        text(p, at + vec2(30.0, 0.0), Side::Left, name, font(15.0, Medium), INK);
    }
    let last = if matches!(chart.period, Period::Last(_)) { "지금".into() } else { ask::clock(chart.to) };
    for i in 0..=4 {
        let part = i as f32 / 4.0;
        let at = pos2(rect.left() + rect.width() * part, rect.bottom() + 16.0);
        let side = [Side::Left, Side::Center, Side::Center, Side::Center, Side::Right][i];
        let t = chart.from + (chart.to - chart.from) * i as i64 / 4;
        // 하루 안이라 날짜는 없어도 헷갈리지 않는다.
        let s = if i == 4 { last.clone() } else { ask::clock(t).rsplit(' ').next().unwrap_or_default().to_owned() };
        text(p, at, side, &s, font(13.0, Regular), DIM);
    }
}

/// 선 아래를 칠한다. 기록이 빈 곳은 비워 둔다.
fn under(p: &Painter, rect: Rect, points: &[Point], span: (i64, i64), by: fn(&Point) -> f64, color: Color32) {
    let len = (span.1 - span.0).max(1) as f32;
    let at = |q: &Point| {
        let x = rect.left() + ((q.t - span.0) as f32 / len).clamp(0.0, 1.0) * rect.width();
        pos2(x, rect.bottom() - 1.0 - (by(q) / 100.0).clamp(0.0, 1.0) as f32 * (rect.height() - 2.0))
    };
    let gap = gap(points);
    let mut mesh = Mesh::default();
    for w in points.windows(2).filter(|w| w[1].t - w[0].t <= gap) {
        let (a, b, first) = (at(&w[0]), at(&w[1]), mesh.vertices.len() as u32);
        for corner in [a, b, pos2(b.x, rect.bottom()), pos2(a.x, rect.bottom())] {
            mesh.colored_vertex(corner, color);
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first, first + 2, first + 3);
    }
    p.add(mesh);
}

fn lane(ui: &mut Ui, l: &Lane<'_>, chart: &Chart, time: Rect, v: &mut View) {
    let name = l.unit.name();
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), LANE), Sense::click());
    let on = v.lane.as_ref() == Some(&l.unit);
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, on, &name));
    let p = ui.painter();
    if on || r.hovered() || r.has_focus() {
        p.rect_filled(rect, 8.0, SOFT);
    }
    if on && std::mem::take(&mut v.aim) {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    let y = rect.center().y;
    icon(p, pos2(rect.left() + 14.0, y), 18.0, l.unit.icon(), DIM);
    fit(p, pos2(rect.left() + 34.0, y), Side::Left, &name, font(15.0, Medium), INK, NAMES - 44.0);
    let line = Rect::from_x_y_ranges(time.x_range(), y - 10.0..=y + 10.0);
    p.rect_filled(line, 5.0, DEEP);
    for (a, b) in &chart.away {
        p.rect_filled(
            Rect::from_x_y_ranges(place(chart, time, *a)..=place(chart, time, *b), line.y_range()),
            0.0,
            AWAY,
        );
    }
    let mut over = None;
    for e in &l.events {
        let (a, b) = (place(chart, time, e.start), place(chart, time, e.end.unwrap_or(chart.to)));
        let a = a.min(line.right() - LEAST);
        let bar = Rect::from_x_y_ranges(a..=b.max(a + LEAST), line.y_range());
        p.rect_filled(bar, 4.0, HOT);
        if r.hover_pos().is_some_and(|q| bar.expand(2.0).contains(q)) {
            over = Some(*e);
        }
    }
    if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        v.lane = (!on).then(|| l.unit.clone());
        v.at = None;
    }
    if let Some(e) = over {
        let s = format!("{}\n{}{}", ask::when(e), ask::what(e), ask::most(e));
        ui.interact(rect, ui.scope_id().with(("bar", &name)), Sense::hover()).on_hover_text_at_pointer(s);
    }
}

fn pane(ui: &mut Ui, rect: Rect, chart: &Chart, all: &[Lane<'_>], data: &Data, v: &View) {
    ui.painter().rect_filled(rect, 14.0, SOFT);
    let inner = rect.shrink(18.0);
    let mut ui = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::top_down(Align::Min)));
    let ui = &mut ui;
    ScrollArea::vertical().id_salt("pane").auto_shrink(false).show(ui, |ui| {
        ui.set_width(inner.width());
        if let Some(l) = v.lane.as_ref().and_then(|u| all.iter().find(|l| l.unit == *u)) {
            return happened(ui, l);
        }
        let title = match (v.at, chart.period) {
            (Some(t), _) => ask::clock(t / chart.period.step() * chart.period.step()),
            (None, Period::Away(..)) => "자리 비운 동안".into(),
            (None, Period::Last(secs)) => format!("{}시간 평균", secs / 3600),
        };
        head(ui, &title);
        let (total, mean): (Option<(f64, f64)>, Option<&Mean>) = match v.at {
            None => {
                let n = chart.points.len() as f64;
                let sum = |f: fn(&Point) -> f64| chart.points.iter().map(f).sum::<f64>() / n;
                ((n > 0.0).then(|| (sum(|p| p.cpu), sum(|p| p.mem))), Some(&*chart.mean))
            }
            Some(at) => {
                let step = chart.period.step();
                let found = chart.points.iter().find(|p| p.t == at / step * step).map(|p| (p.cpu, p.mem));
                (found, data.past.at.as_ref().filter(|(t, _)| *t == at).map(|(_, m)| m))
            }
        };
        let Some((cpu, mem)) = total else {
            note(ui, "이때의 기록이 없습니다. PC가 절전 상태였거나 Moonlet이 꺼져 있었습니다.", DIM);
            return;
        };
        let Some(mean) = mean else { return };
        let mut units: HashMap<Unit, (f64, f64)> = HashMap::new();
        for (key, c, m) in mean {
            let u = units.entry(Unit::of(key)).or_default();
            u.0 += c;
            u.1 += m;
        }
        let known: f64 = units.values().map(|v| v.1).sum();
        let whole = data.now.as_ref().map_or(0.0, |(_, _, f)| mb(f.totals.mem_total)) * mem / 100.0;
        let top = |f: fn(&(f64, f64)) -> f64, left: f64| {
            let mut all: Vec<(String, f64)> = units.iter().map(|(u, v)| (u.name(), f(v))).collect();
            if left > 0.0 {
                all.push((Unit::Outside.name(), left));
            }
            all.sort_by(|a, b| b.1.total_cmp(&a.1));
            all.truncate(5);
            all
        };
        bars(ui, &format!("CPU {}", pct(cpu)), &top(|v| v.0, 0.0), INK, pct);
        ui.add_space(14.0);
        bars(ui, &format!("메모리 {mem:.0}%"), &top(|v| v.1, whole - known), MEM, ask::gb);
    });
}

fn head(ui: &mut Ui, s: &str) {
    let h = wrap(ui.painter(), ui.cursor().min, s, font(22.0, Bold), INK, ui.available_width(), 2);
    ui.add_space(h + 10.0);
}

fn note(ui: &mut Ui, s: &str, color: Color32) {
    if !s.is_empty() {
        let h = wrap(ui.painter(), ui.cursor().min, s, font(14.0, Regular), color, ui.available_width(), 8);
        ui.add_space(h + 2.0);
    }
}

fn bars(ui: &mut Ui, title: &str, all: &[(String, f64)], color: Color32, show: fn(f64) -> String) {
    let rect = strip(ui, 30.0);
    num(ui.painter(), rect.left_center(), Side::Left, title, font(14.0, Medium), DIM);
    let most = all.first().map_or(1.0, |(_, v)| *v).max(1e-6);
    for (name, value) in all {
        let rect = strip(ui, 42.0);
        let p = ui.painter();
        let y = rect.top() + 14.0;
        let used = num(p, pos2(rect.right(), y), Side::Right, &show(*value), font(14.0, Bold), INK);
        fit(p, pos2(rect.left(), y), Side::Left, name, font(14.0, Medium), INK, rect.width() - used - 10.0);
        let width = ((value / most) as f32 * rect.width()).max(4.0);
        p.rect_filled(Rect::from_min_size(pos2(rect.left(), rect.top() + 26.0), vec2(width, 8.0)), 4.0, color);
    }
}

/// 고른 줄에서 있었던 일을 종류별로 모은다.
fn happened(ui: &mut Ui, l: &Lane<'_>) {
    head(ui, &l.unit.name());
    let rect = strip(ui, 50.0);
    // 한 번 있었던 일은 횟수보다 얼마나 이어졌는지가 궁금하다.
    let once = l.events.len() == 1 && l.secs >= 60;
    let s = if once { ask::long(l.secs) } else { format!("{}번", l.events.len()) };
    num(ui.painter(), rect.left_center(), Side::Left, &s, font(if once { 32.0 } else { 44.0 }, Bold), INK);
    if !once && l.secs >= 60 {
        note(ui, &format!("합쳐서 {}", ask::long(l.secs)), INK);
    }
    if l.events.iter().any(|e| e.end.is_none()) {
        note(ui, "지금도 계속됩니다.", INK);
    }
    let name = |e: &Event| e.item.as_ref().map(|k| unit::label(k).to_owned()).unwrap_or_default();
    let mut kinds: Vec<(String, What, Vec<&Event>)> = Vec::new();
    for e in &l.events {
        let n = name(e);
        match kinds.iter_mut().find(|(m, w, _)| *m == n && *w == e.what) {
            Some((_, _, all)) => all.push(e),
            None => kinds.push((n, e.what, vec![e])),
        }
    }
    let many = kinds.iter().any(|(n, _, _)| *n != kinds[0].0) || kinds[0].0 != l.unit.name() && !kinds[0].0.is_empty();
    for (n, _, all) in &kinds {
        ui.add_space(14.0);
        if many {
            note(ui, n, INK);
        }
        let Some(top) = all.iter().max_by(|a, b| a.peak.total_cmp(&b.peak)) else { continue };
        let h = wrap(ui.painter(), ui.cursor().min, &said(top), font(15.0, Bold), HOT, ui.available_width(), 2);
        ui.add_space(h + 2.0);
        note(ui, &more(top), DIM);
        let last = all.iter().max_by_key(|e| e.start).unwrap_or(top);
        let when = ask::when(last);
        note(ui, &if all.len() > 1 { format!("{}번, 마지막 {when}", all.len()) } else { when }, DIM);
    }
}
