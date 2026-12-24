//! 고른 것을 오른쪽에 자세히 보인다. 끄기와 멈추기는 여기서만 한다.

use eframe::egui::{Color32, Rect, ScrollArea, Sense, Shape, Stroke, Ui, UiBuilder, pos2, vec2};
use moonlet::ask;
use moonlet::bank;
use moonlet::detect;
use moonlet::group::{Key, Kind, Usage};
use moonlet::store::{Baseline, More, Range, What, mb};

use super::{Act, By, Tab, View, item, pct};
use crate::feed::{DETAIL, Data, Frame, Open, Row};
use crate::icon::{Icon, icon};
use crate::theme::*;
use crate::unit::{self, Unit, groups};

const WIDTH: f32 = 340.0;
const BACKGROUND: Color32 = Color32::from_rgb(30, 32, 35);
const FEW: usize = 12;

/// 여러 세션이 한데 묶인 클로드와 Windows, 은행 보안 프로그램에는 끄는 단추를 두지 않는다.
pub fn can_end(r: &Row) -> bool {
    let key = &r.usage.key;
    matches!(key.kind, Kind::Dev | Kind::App) && !r.procs.is_empty() && key.name != "claude" && key.place != bank::PLACE
}

/// 보통(8)인 것이 없고 한 단계 낮은(6) 것이 있으면 우리가 낮춘 것으로 본다.
fn slowed(rows: &[&Row]) -> bool {
    let mut all = rows.iter().flat_map(|r| &r.procs);
    all.clone().any(|c| c.priority == 6) && all.all(|c| c.priority != 8)
}

struct Part {
    name: String,
    /// 이름 뒤에 흐리게 붙는 말.
    extra: String,
    cpu: Option<f64>,
    mem: f64,
    key: Option<Key>,
}

/// 옆에 보일 내용.
struct Look<'a> {
    icon: Icon,
    name: String,
    place: String,
    sum: Usage,
    usual: Option<(Range, Range)>,
    borrowed: bool,
    more: More,
    rows: Vec<&'a Row>,
    parts: Vec<Part>,
    /// 도커가 알려 준 값이 아직 없을 때의 안내.
    note: &'static str,
    /// 프로세스에 잡히지 않는 메모리가 섞여 지난 기록과 비교할 수 없다.
    mixed: bool,
}

fn look<'a>(open: &Open, frame: &'a Frame, data: &Data) -> Look<'a> {
    let detail = data.past.detail.as_ref().filter(|(o, _)| o == open).map(|(_, d)| d);
    match open {
        Open::Item(key) => {
            let row = frame.rows.iter().find(|r| r.usage.key == *key);
            let mut look = Look {
                icon: unit::icon(key),
                name: unit::label(key).to_owned(),
                place: if key.kind == Kind::App { String::new() } else { unit::short(&key.place).to_owned() },
                sum: row.map(|r| r.usage.clone()).unwrap_or_default(),
                usual: row.and_then(|r| r.usual).map(|b| (b.cpu, b.mem)),
                borrowed: row.and_then(|r| r.usual).is_some_and(|b| b.borrowed),
                more: row.map(|r| r.more.clone()).unwrap_or_default(),
                rows: row.into_iter().collect(),
                parts: Vec::new(),
                note: "",
                mixed: false,
            };
            if key.kind == Kind::Docker {
                match data.inside.as_deref().filter(|(k, _)| k == key) {
                    Some((_, Some(all))) => {
                        let part = |c: &moonlet::docker::Inner| Part {
                            name: c.name.clone(),
                            extra: String::new(),
                            cpu: None,
                            mem: mb(c.mem),
                            key: None,
                        };
                        look.parts = all.iter().map(part).collect();
                    }
                    Some((_, None)) => look.note = "컨테이너 안의 프로세스를 읽지 못했습니다.",
                    None => look.note = "컨테이너 안의 프로세스를 읽는 중입니다.",
                }
            } else {
                let part = |c: &crate::feed::Child| {
                    let mut extra = vec![c.id.pid.to_string()];
                    if !c.ports.is_empty() {
                        extra.push(ask::ports(&c.ports));
                    }
                    if c.gpu >= 1.0 || mb(c.vram) >= 100.0 {
                        extra.push(format!("GPU {} {}", pct(c.gpu), ask::gb(mb(c.vram))));
                    }
                    Part {
                        name: c.name.strip_suffix(".exe").unwrap_or(&c.name).to_owned(),
                        extra: extra.join(", "),
                        cpu: Some(c.cpu),
                        mem: mb(c.mem),
                        key: None,
                    }
                };
                look.parts = look.rows.iter().flat_map(|r| &r.procs).map(part).collect();
            }
            look
        }
        Open::Unit(u) => {
            let group = groups(&frame.rows).into_iter().find(|g| g.unit == *u);
            let (mut sum, rows) = group.map(|g| (g.sum, g.rows)).unwrap_or_default();
            let part = |r: &&Row| Part {
                name: unit::label(&r.usage.key).to_owned(),
                extra: if r.usage.procs > 1 { format!("{}개", r.usage.procs) } else { String::new() },
                cpu: Some(r.usage.cpu),
                mem: mb(r.usage.mem),
                key: Some(r.usage.key.clone()),
            };
            let mut parts: Vec<Part> = rows.iter().map(part).collect();
            let mut more = More::default();
            for r in &rows {
                // 앱이 여는 포트는 많고 뜻이 없어 묶음을 열어야 나온다.
                if r.usage.key.kind == Kind::Dev {
                    more.ports.extend(&r.more.ports);
                }
                more.started = more.started.into_iter().chain(r.more.started).min();
            }
            more.ports.sort_unstable();
            more.ports.dedup();
            let mixed = *u == Unit::Windows;
            if mixed {
                let known: u64 = frame.rows.iter().map(|r| r.usage.mem).sum();
                let left = frame.totals.mem_used.saturating_sub(known);
                sum.mem += left;
                parts.push(Part {
                    name: "커널과 드라이버".into(),
                    extra: String::new(),
                    cpu: None,
                    mem: mb(left),
                    key: None,
                });
            }
            Look {
                icon: u.icon(),
                name: u.name(),
                place: String::new(),
                sum,
                usual: detail.and_then(|d| d.usual),
                borrowed: false,
                more,
                rows,
                parts,
                note: "",
                mixed,
            }
        }
    }
}

pub fn ui(ui: &mut Ui, window: Rect, data: &Data, v: &mut View, act: &mut Option<Act>) {
    if !matches!(v.tab, Tab::Now | Tab::Dev | Tab::All) {
        return;
    }
    let (Some(open), Some((_, now, frame))) = (v.open.clone(), &data.now) else {
        return;
    };
    let look = look(&open, frame, data);
    let rect = window.with_min_x(window.right() - WIDTH);
    // 뒤에 있는 것이 눌리지 않게 먼저 자리를 차지한다.
    ui.interact(rect, ui.scope_id().with("side"), Sense::click_and_drag());
    let p = ui.painter();
    for i in 0..12 {
        let x = rect.left() - i as f32 * 2.0;
        let shade = Color32::from_black_alpha(90 - i * 7);
        p.rect_filled(Rect::from_x_y_ranges(x - 2.0..=x, rect.y_range()), 0.0, shade);
    }
    let round = eframe::egui::CornerRadius { ne: 14, se: 14, nw: 0, sw: 0 };
    p.rect_filled(rect, round, BACKGROUND);
    let inner = Rect::from_min_max(rect.min + vec2(20.0, 16.0), rect.max - vec2(20.0, 20.0));

    let y = inner.top() + 18.0;
    let mut x = inner.left();
    if let Some(unit) = v.back.clone() {
        let spot = Rect::from_center_size(pos2(x + 8.0, y), vec2(32.0, 36.0));
        let r = press(ui, spot, "뒤로");
        icon(ui.painter(), spot.center(), 20.0, Icon::Back, if r.hovered() { INK } else { DIM });
        if r.clicked() {
            v.open(Some(Open::Unit(unit)));
        }
        x += 28.0;
    }
    let p = ui.painter();
    icon(p, pos2(x + 11.0, y), 22.0, look.icon, INK);
    x += 32.0;
    let width = inner.right() - 40.0 - x;
    let up = if look.place.is_empty() { 0.0 } else { 9.0 };
    fit(p, pos2(x, y - up), Side::Left, &look.name, font(18.0, Bold), INK, width);
    fit(p, pos2(x, y + 13.0), Side::Left, &look.place, font(14.0, Regular), DIM, width);
    let spot = Rect::from_center_size(pos2(inner.right() - 12.0, y), vec2(36.0, 36.0));
    let r = press(ui, spot, "닫기");
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(spot, 9.0, BAND);
    }
    icon(ui.painter(), spot.center(), 20.0, Icon::Close, if r.hovered() { INK } else { DIM });
    if r.clicked() {
        v.open(None);
    }

    let foot = feet(ui, inner, &look, v, act);
    let area = Rect::from_min_max(pos2(inner.left(), inner.top() + 48.0), pos2(inner.right(), foot - 12.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(area));
    ScrollArea::vertical().id_salt("detail").auto_shrink(false).show(&mut child, |ui| {
        ui.set_width(area.width());
        if look.rows.is_empty() {
            let rect = strip(ui, 40.0);
            let s = "지금은 실행 중이 아닙니다.";
            text(ui.painter(), rect.left_center(), Side::Left, s, font(15.0, Regular), DIM);
        } else {
            meters(ui, &look);
            facts(ui, &look, *now);
        }
        let by = if v.tab == Tab::Now && v.by == By::Cpu || v.tab == Tab::All && v.sort == By::Cpu {
            By::Cpu
        } else {
            By::Mem
        };
        // 컨테이너 안의 프로세스는 메모리만 안다.
        let by = if look.parts.iter().all(|p| p.cpu.is_none()) { By::Mem } else { by };
        graph(ui, &open, &look, data, by, *now);
        parts(ui, &open, &look, by, v);
    });
}

fn meters(ui: &mut Ui, look: &Look<'_>) {
    let usual = look.usual.map(|(cpu, mem)| Baseline { cpu, mem, ..Default::default() });
    let odd = usual.as_ref().map(|b| detect::odd(&look.sum, b)).unwrap_or_default();
    let mem = usual.filter(|_| !look.mixed).map(|b| b.mem.hi);
    meter(ui, "CPU", look.sum.cpu, usual.map(|b| b.cpu.hi), 5.0, odd.contains(&What::Cpu), INK, pct);
    let hot = odd.contains(&What::Memory) && !look.mixed;
    meter(ui, "메모리", mb(look.sum.mem), mem, 200.0, hot, MEM, ask::gb);
}

#[expect(clippy::too_many_arguments)]
fn meter(
    ui: &mut Ui, name: &str, value: f64, usual: Option<f64>, least: f64, hot: bool, color: Color32,
    show: fn(f64) -> String,
) {
    let rect = strip(ui, if usual.is_some() { 88.0 } else { 66.0 });
    let p = ui.painter();
    let y = rect.top() + 18.0;
    text(p, pos2(rect.left(), y + 3.0), Side::Left, name, font(15.0, Medium), INK);
    num(p, pos2(rect.right(), y), Side::Right, &show(value), font(28.0, Bold), INK);
    let line = Rect::from_min_size(pos2(rect.left(), rect.top() + 38.0), vec2(rect.width(), 14.0));
    let most = value.max(usual.unwrap_or_default()).max(least) * 1.25;
    gauge(p, line, value / most, if hot { HOT } else { color });
    if let Some(u) = usual {
        let x = line.left() + (u / most) as f32 * line.width();
        let mark = Rect::from_center_size(pos2(x, line.center().y), vec2(3.0, 22.0));
        p.rect_filled(mark, 1.5, DIM);
        let s = format!("평소 {} 아래", show(u));
        let half = num_width(p, &s, &font(13.0, Regular)) / 2.0;
        let x = x.clamp(line.left() + half, line.right() - half);
        num(p, pos2(x, line.bottom() + 16.0), Side::Center, &s, font(13.0, Regular), DIM);
    }
}

/// 이름과 값이 한 줄씩. 없는 것은 쓰지 않는다.
fn facts(ui: &mut Ui, look: &Look<'_>, now: i64) {
    let u = &look.sum;
    let mut all: Vec<(&str, String)> = Vec::new();
    if !look.more.ports.is_empty() {
        all.push(("포트", ask::ports(&look.more.ports).trim_start_matches("포트 ").to_owned()));
    }
    if let Some(s) = look.more.started {
        all.push(("켜진 지", ask::long(now - s)));
    }
    if let Some(s) = ask::resting(&look.more, now) {
        all.push(("쉬는 중", format!("{}째", ask::long(s))));
    }
    if ask::uses_gpu(u) {
        all.push(("GPU", format!("{}, {}", pct(u.gpu), ask::gb(mb(u.vram)))));
    }
    if u.io >= 100_000.0 {
        all.push(("디스크", format!("{}/s", ask::size(u.io))));
    }
    if u.net >= 1024.0 {
        all.push(("네트워크", format!("{}/s", ask::size(u.net))));
    }
    if look.usual.is_none() && !look.mixed {
        all.push(("평소", "기록이 더 쌓여야 압니다".into()));
    } else if look.borrowed {
        all.push(("평소", "다른 곳의 같은 작업 기준".into()));
    }
    for (name, value) in all {
        let rect = strip(ui, 26.0);
        let w = text(ui.painter(), rect.left_center(), Side::Left, name, font(14.0, Regular), DIM);
        let f = font(14.0, Medium);
        fit(ui.painter(), rect.right_center(), Side::Right, &value, f, INK, rect.width() - w - 12.0);
    }
    ui.add_space(12.0);
}

fn graph(ui: &mut Ui, open: &Open, look: &Look<'_>, data: &Data, by: By, now: i64) {
    let Some((_, d)) = data.past.detail.as_ref().filter(|(o, _)| o == open) else {
        return;
    };
    if d.points.len() < 2 || look.mixed && by == By::Mem {
        return;
    }
    let cpu = by == By::Cpu;
    let (of, color): (fn(&crate::feed::Point) -> f64, _) = if cpu { (|q| q.cpu, INK) } else { (|q| q.mem, MEM) };
    let top = d.points.iter().map(of).fold(if cpu { 1.0 } else { 50.0 }, f64::max);
    let head = strip(ui, 26.0);
    let name = format!("최근 {}시간 {}", DETAIL / 3600, if cpu { "CPU" } else { "메모리" });
    let said = format!("최고 {}", if cpu { pct(top) } else { ask::gb(top) });
    text(ui.painter(), head.left_center(), Side::Left, &name, font(14.0, Regular), DIM);
    num(ui.painter(), head.right_center(), Side::Right, &said, font(14.0, Regular), DIM);
    let rect = strip(ui, 72.0);
    ui.painter().rect_filled(rect, 8.0, DEEP);
    curve(ui.painter(), rect.shrink(4.0), &d.points, (now - DETAIL, now), top * 1.1, of, Stroke::new(2.0, color));
    ui.add_space(16.0);
}

fn parts(ui: &mut Ui, open: &Open, look: &Look<'_>, by: By, v: &mut View) {
    if !look.note.is_empty() {
        let rect = strip(ui, 26.0);
        fit(ui.painter(), rect.left_center(), Side::Left, look.note, font(14.0, Regular), DIM, rect.width());
        return;
    }
    if look.parts.len() < 2 && matches!(open, Open::Unit(_)) {
        return;
    }
    let cpu = by == By::Cpu;
    let value = |p: &Part| if cpu { p.cpu.unwrap_or_default() } else { p.mem };
    let mut all: Vec<&Part> = look.parts.iter().collect();
    all.sort_by(|a, b| value(b).total_cmp(&value(a)));
    let most = all.first().map_or(1.0, |p| value(p)).max(1e-6);
    for (i, part) in all.iter().take(FEW).enumerate() {
        let rect = strip(ui, 40.0);
        let r = part.key.as_ref().map(|k| (k, press(ui, rect, &format!("{} 열기", k.title()))));
        let p = ui.painter();
        if r.as_ref().is_some_and(|(_, r)| r.hovered() || r.has_focus()) {
            p.rect_filled(rect.expand2(vec2(8.0, 1.0)), 8.0, SOFT);
        }
        let y = rect.top() + 13.0;
        let shown = if cpu { pct(value(part)) } else { ask::gb(value(part)) };
        let used = num(p, pos2(rect.right(), y), Side::Right, &shown, font(14.0, Bold), INK);
        let width = rect.width() - used - 12.0;
        let w = fit(p, pos2(rect.left(), y), Side::Left, &part.name, font(14.0, Medium), INK, width);
        let at = pos2(rect.left() + w + 8.0, y);
        if width - w > 30.0 {
            fit(p, at, Side::Left, &part.extra, font(13.0, Regular), DIM, width - w - 8.0);
        }
        let line = vec2(((value(part) / most) as f32 * rect.width()).max(4.0), 8.0);
        let color = if cpu { INK } else { MEM };
        p.rect_filled(Rect::from_min_size(pos2(rect.left(), rect.top() + 25.0), line), 4.0, color);
        if let Some((key, _)) = r.filter(|(_, r)| r.clicked()) {
            let from = match open {
                Open::Unit(u) => Some(u.clone()),
                Open::Item(_) => None,
            };
            v.open(item(key));
            v.back = from;
        }
        if i + 1 == FEW && all.len() > FEW {
            let rect = strip(ui, 26.0);
            let s = format!("그 밖에 {}개", all.len() - FEW);
            text(ui.painter(), rect.left_center(), Side::Left, &s, font(14.0, Regular), DIM);
        }
    }
}

/// 아래에 붙는 단추. 단추가 차지한 곳의 위쪽을 돌려준다.
fn feet(ui: &mut Ui, inner: Rect, look: &Look<'_>, v: &mut View, act: &mut Option<Act>) -> f32 {
    let rows: Vec<&Row> = look.rows.iter().copied().filter(|r| can_end(r)).collect();
    let containers: Vec<String> = match v.open {
        Some(Open::Item(_)) => look.more.containers.clone(),
        _ => Vec::new(),
    };
    let stop = !containers.is_empty();
    if rows.is_empty() && !stop {
        return inner.bottom();
    }
    let line = inner.with_min_y(inner.bottom() - 44.0);
    let ids = || rows.iter().flat_map(|r| r.procs.iter().map(|c| c.id)).collect::<Vec<_>>();
    let [a, b] = [0, 1].map(|i| cells(line, 2).nth(i).unwrap_or(line));
    if !v.confirm {
        if stop {
            if button(ui, line, "컨테이너 멈추기", "컨테이너 멈추기", BAND, INK).clicked() {
                v.confirm = true;
            }
            return line.top();
        }
        let slow = slowed(&rows);
        let name = if slow { "우선순위 되돌리기" } else { "우선순위 낮추기" };
        let help = "다른 프로그램이 바쁠 때 CPU를 양보하게 합니다. 끄지 않고 언제든 되돌릴 수 있습니다.";
        if button(ui, a, name, name, BAND, INK).on_hover_text(help).clicked() {
            *act = Some(Act::Slow(ids(), !slow));
        }
        if button(ui, b, "끄기", "끄기", BAND, INK).clicked() {
            v.confirm = true;
        }
        return line.top();
    }
    let agents = look.rows.iter().any(|r| r.usage.key.kind == Kind::Agent);
    let said = if stop {
        "이 컨테이너를 쓰는 서버의 연결이 끊깁니다. 컨테이너와 데이터는 지우지 않습니다.".to_owned()
    } else {
        format!(
            "프로세스 {}개를 바로 끕니다. 저장하지 않은 내용은 사라집니다.{}",
            ids().len(),
            if agents { " 클로드 세션은 그대로 둡니다." } else { "" }
        )
    };
    let at = pos2(inner.left(), line.top() - 74.0);
    ui.painter().add(Shape::hline(inner.x_range(), at.y - 12.0, Stroke::new(1.0, BAND)));
    wrap(ui.painter(), at, &said, font(14.0, Regular), INK, inner.width(), 3);
    if button(ui, a, "취소", "취소", BAND, INK).clicked() {
        v.confirm = false;
    }
    let label = if stop { "멈추기" } else { "바로 끄기" };
    if button(ui, b, label, label, HOT, DARK).clicked() {
        *act = Some(if stop { Act::Stop(look.name.clone(), containers) } else { Act::End(ids()) });
        v.confirm = false;
    }
    at.y - 12.0
}
