//! 「개발」 탭. 켜 둔 것마다 카드 한 장이다.

use eframe::egui::{Color32, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use moonlet::ask;
use moonlet::group::{Key, Kind};
use moonlet::store::mb;

use super::{Act, View, item, pct, say, side};
use crate::feed::{Data, Frame, Open, Row};
use crate::icon::{Icon, icon};
use crate::theme::*;
use crate::unit::{Unit, places};

const CARD: f32 = 190.0;
const NARROW: f32 = 250.0;

struct Card<'a> {
    open: Open,
    name: String,
    icon: Icon,
    cpu: f64,
    mem: f64,
    /// 메모리를 많이 쓰는 것부터.
    rows: Vec<&'a Row>,
    ports: Vec<u16>,
    /// 모두 쉰 시간(초).
    rest: Option<i64>,
}

fn cards(frame: &Frame, now: i64) -> Vec<Card<'_>> {
    let mut out = Vec::new();
    for g in places(frame) {
        let mut rows: Vec<&Row> = g.pieces.iter().map(|p| p.row).collect();
        if g.unit == Unit::Docker {
            // 도커 자체가 아니라 컨테이너마다 한 장이다.
            for r in rows.into_iter().filter(|r| r.usage.key.kind == Kind::Docker) {
                let key = &r.usage.key;
                out.push(Card {
                    open: Open::Item(key.clone()),
                    name: key.name.clone(),
                    icon: Icon::Ship,
                    cpu: r.usage.cpu,
                    mem: mb(r.usage.mem),
                    rows: vec![r],
                    ports: Vec::new(),
                    rest: None,
                });
            }
            continue;
        }
        let dev: Vec<&&Row> = rows.iter().filter(|r| r.usage.key.kind == Kind::Dev).collect();
        if dev.is_empty() {
            continue;
        }
        let mut ports: Vec<u16> = dev.iter().flat_map(|r| r.more.ports.iter().copied()).collect();
        ports.sort_unstable();
        ports.dedup();
        let rest = dev.iter().map(|r| ask::resting(&r.more, now)).collect::<Option<Vec<_>>>();
        rows.sort_by_key(|r| std::cmp::Reverse(r.usage.mem));
        out.push(Card {
            name: g.unit.name(),
            icon: g.unit.icon(),
            open: Open::Unit(g.unit),
            cpu: g.sum.cpu,
            mem: mb(g.sum.mem),
            rows,
            ports,
            rest: rest.and_then(|all| all.into_iter().min()),
        });
    }
    out.sort_by(|a, b| b.mem.total_cmp(&a.mem));
    out
}

pub fn ui(ui: &mut Ui, rect: Rect, data: &Data, v: &mut View, act: &mut Option<Act>) {
    let Some((_, now, frame)) = &data.now else {
        return say(ui.painter(), rect, "값을 읽는 중입니다.");
    };
    let mut all = cards(frame, *now);
    // 값이 비슷한 카드가 2초마다 자리를 바꾸면 누를 수 없다.
    all.sort_by_key(|c| std::cmp::Reverse((c.mem / 100.0).round() as i64));
    let mut agents: Vec<&Row> = frame.rows.iter().filter(|r| r.usage.key.kind == Kind::Agent).collect();
    if all.is_empty() && agents.is_empty() {
        return say(ui.painter(), rect, "켜 둔 개발 서버나 컨테이너가 없습니다.");
    }
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    ScrollArea::vertical().id_salt("cards").auto_shrink(false).show(&mut inner, |ui| {
        let columns = ((rect.width() + GAP) / (NARROW + GAP)).floor().clamp(1.0, 5.0) as usize;
        for line in all.chunks(columns) {
            let row = strip(ui, CARD);
            ui.add_space(GAP);
            for (cell, c) in cells(row, columns).zip(line) {
                card(ui, cell, c, v, act);
            }
        }
        agents.sort_by_key(|r| std::cmp::Reverse(r.usage.mem));
        if !agents.is_empty() {
            let rect = strip(ui, 120.0);
            sessions(ui, rect, &agents, v);
        }
    });
}

fn card(ui: &mut Ui, rect: Rect, c: &Card<'_>, v: &mut View, act: &mut Option<Act>) {
    let r = press(ui, rect, &c.name);
    let p = ui.painter();
    p.rect_filled(rect, 14.0, if r.hovered() || r.has_focus() { LINE } else { SOFT });
    if r.clicked() {
        v.open(Some(c.open.clone()));
    }
    let inner = rect.shrink(16.0);
    let y = inner.top() + 12.0;
    icon(p, pos2(inner.left() + 10.0, y), 20.0, c.icon, INK);
    fit(p, pos2(inner.left() + 28.0, y), Side::Left, &c.name, font(16.0, Bold), INK, inner.width() - 28.0);
    let y = inner.top() + 52.0;
    let w = num(p, pos2(inner.left(), y), Side::Left, &ask::gb(c.mem), font(30.0, Bold), INK);
    num(p, pos2(inner.left() + w + 14.0, y + 4.0), Side::Left, &format!("CPU {}", pct(c.cpu)), font(16.0, Bold), DIM);

    // 무엇이 메모리를 나눠 쓰는가.
    let line = Rect::from_min_size(pos2(inner.left(), inner.top() + 78.0), vec2(inner.width(), 26.0));
    p.rect_filled(line, 7.0, DEEP);
    let weight = |r: &Row| (mb(r.usage.mem)).max(c.mem * 0.04).max(1.0);
    let whole: f64 = c.rows.iter().map(|r| weight(r)).sum();
    let mut x = line.left();
    let mut over = None;
    for row in &c.rows {
        let w = (weight(row) / whole) as f32 * line.width();
        let part = Rect::from_min_size(pos2(x, line.top()), vec2((w - 2.0).max(1.0), line.height()));
        x += w;
        p.rect_filled(part, 5.0, if row.usage.key.kind == Kind::Agent { AGENT } else { MEM });
        if part.width() > 20.0 {
            icon(p, part.center(), 16.0, kind(&row.usage.key), DARK);
        }
        if r.hover_pos().is_some_and(|at| part.contains(at)) {
            over = Some(format!("{} {}", row.usage.key.name, ask::gb(mb(row.usage.mem))));
        }
    }
    if let Some(s) = over {
        r.on_hover_text_at_pointer(s);
    }

    let foot = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 34.0), inner.max);
    let stop = c.rows.iter().any(|r| !r.more.containers.is_empty());
    let mut right = foot.right();
    if stop || c.rows.iter().any(|r| side::can_end(r)) {
        let label = if stop { "멈추기" } else { "끄기" };
        let w = wide(ui.painter(), label, &font(14.0, Bold)) + 24.0;
        let spot = Rect::from_min_max(pos2(right - w, foot.top()), foot.max);
        right = spot.left() - 8.0;
        // 여기서 바로 끄지 않고, 무엇이 꺼지는지 옆에 보이며 한 번 더 묻는다.
        if button(ui, spot, &format!("{} {label}", c.name), label, BAND, INK).clicked() {
            v.open(Some(c.open.clone()));
            v.confirm = true;
        }
    }
    let mut x = foot.left();
    for port in &c.ports {
        let s = port.to_string();
        let w = num_width(ui.painter(), &s, &font(14.0, Bold)) + 44.0;
        if x + w > right {
            break;
        }
        let spot = Rect::from_min_size(pos2(x, foot.top()), vec2(w, foot.height()));
        let r = button(ui, spot, &format!("{port} 열기"), "", INK, DARK);
        icon(ui.painter(), pos2(spot.left() + 20.0, spot.center().y), 16.0, Icon::Globe, DARK);
        num(ui.painter(), pos2(spot.left() + 34.0, spot.center().y), Side::Left, &s, font(14.0, Bold), DARK);
        if r.on_hover_text(format!("브라우저에서 localhost:{port}을 엽니다.")).clicked() {
            *act = Some(Act::Browse(*port));
        }
        x += w + 8.0;
    }
    if let Some(secs) = c.rest {
        // 카드가 좁아 큰 단위만 쓴다. 자세한 값은 옆 칸에 있다.
        let s = format!("{}째 쉼", ask::long(secs).split(' ').next().unwrap_or_default());
        if x + 22.0 < right {
            icon(ui.painter(), pos2(x + 8.0, foot.center().y), 16.0, Icon::Moon, DIM);
            let f = font(14.0, Medium);
            fit(ui.painter(), pos2(x + 22.0, foot.center().y), Side::Left, &s, f, DIM, right - x - 22.0);
        }
    }
}

fn kind(key: &Key) -> Icon {
    let test = ["test", "Playwright", "테스트"].iter().any(|t| key.name.contains(t));
    if key.kind == Kind::Dev && test { Icon::Test } else { crate::unit::icon(key) }
}

fn sessions(ui: &mut Ui, rect: Rect, all: &[&Row], v: &mut View) {
    let p = ui.painter();
    p.rect_filled(rect, 14.0, SOFT);
    let inner = rect.shrink(16.0);
    let y = inner.top() + 10.0;
    icon(p, pos2(inner.left() + 10.0, y), 20.0, Icon::Star, INK);
    let title = format!("클로드 세션이 켜진 곳 {}군데", all.len());
    num(p, pos2(inner.left() + 28.0, y), Side::Left, &title, font(16.0, Bold), INK);
    let mem: f64 = all.iter().map(|r| mb(r.usage.mem)).sum();
    num(p, pos2(inner.right(), y), Side::Right, &ask::gb(mem), font(16.0, Bold), INK);
    let line = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 52.0), inner.max);
    // 작은 것도 가리킬 수 있게 최소 너비를 준다.
    let least = (line.width() / all.len() as f32 * 0.5).min(12.0);
    let free = line.width() - least * all.len() as f32;
    let mut x = line.left();
    for r in all {
        let w = least + (mb(r.usage.mem) / mem.max(1.0)) as f32 * free;
        let part = Rect::from_min_size(pos2(x, line.top()), vec2((w - 3.0).max(1.0), line.height()));
        x += w;
        let key = &r.usage.key;
        let name = if key.place.is_empty() { "저장소 밖" } else { crate::unit::short(&key.place) };
        let s = format!("{name} {}", ask::gb(mb(r.usage.mem)));
        let resp = ui.interact(part, ui.scope_id().with(("session", &key.place)), Sense::click());
        resp.widget_info(|| {
            eframe::egui::WidgetInfo::labeled(eframe::egui::Role::Button, true, format!("클로드 세션 {name}"))
        });
        let back: Color32 = if resp.hovered() || resp.has_focus() { MEM } else { AGENT };
        ui.painter().rect_filled(part, 6.0, back);
        if resp.on_hover_text(s).clicked() {
            v.open(item(key));
        }
    }
}
