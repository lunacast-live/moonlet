//! 가짜 값으로 화면을 그리고 눌러 본다.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{Pos2, ViewportCommand, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use moonlet::group::{Key, Kind, Usage};
use moonlet::pdh::Rates;
use moonlet::sample::{ProcId, Totals};
use moonlet::store::{Baseline, Event, Range, What};

use crate::feed::{Away, Child, Data, Frame, Past, Point, Row};
use crate::panel::{self, Act, Sort, View};
use crate::settings::{Metric, Settings, Shape};
use crate::widget;

const GB: u64 = 1 << 30;

fn key(kind: Kind, place: &str, name: &str) -> Key {
    Key { kind, place: place.into(), name: name.into() }
}

fn row(key: Key, cpu: f64, mem: u64, usual_mem: f64) -> Row {
    let pid = 100 + cpu as u32;
    Row {
        usage: Usage { key, cpu, mem, io: 0.0, net: 0.0, procs: 1 },
        usual: Some(Baseline {
            cpu: Range { lo: 0.0, hi: 60.0 },
            mem: Range { lo: usual_mem / 2.0, hi: usual_mem },
            minutes: 600,
            ..Default::default()
        }),
        procs: vec![Child { id: ProcId { pid, created: 7 }, name: "node.exe".into(), cpu, mem }],
    }
}

fn data() -> Data {
    let t = moonlet::store::now();
    let grown = key(Kind::Dev, "shop", "api");
    let rows = vec![
        row(key(Kind::App, "", "Browser"), 12.0, 6 * GB, 8000.0),
        row(grown.clone(), 3.0, 4 * GB, 900.0),
        row(key(Kind::Agent, "", "claude"), 2.0, GB, 2000.0),
        row(key(Kind::System, "", "Windows"), 1.0, GB, 2000.0),
    ];
    let points: Vec<Point> = (0..60).map(|i| Point { t: t - 3600 + i * 60, cpu: 20.0, mem: 50.0 }).collect();
    let event = Event {
        item: Some(grown),
        what: What::Memory,
        start: t - 1800,
        end: None,
        usual_hi: Some(900.0),
        first: 1000.0,
        peak: 4096.0,
        who: None,
    };
    let frame = Frame {
        totals: Totals { cpu: 18.0, mem_used: 16 * GB, mem_total: 32 * GB },
        rates: Rates { gpu: 5.0, disk: 3.0, net: 2_000_000.0, disk_name: "C:".into() },
        rows,
    };
    let past = Past {
        recording: true,
        hour: points.clone(),
        points,
        events: vec![event.clone()],
        unseen: Some(Away {
            end: t - 600,
            secs: 6600,
            events: vec![event],
            top: vec![(key(Kind::App, "", "Browser"), 9.0)],
        }),
        usual: Some((Range { lo: 5.0, hi: 30.0 }, Range { lo: 40.0, hi: 60.0 })),
        ..Default::default()
    };
    Data { now: Some((Instant::now(), t, Arc::new(frame))), past: Arc::new(past) }
}

#[derive(Default)]
struct Seen {
    settings: Settings,
    view: View,
    ended: Vec<ProcId>,
    collapsed: bool,
}

fn big<'a>(data: &'a Data, seen: &'a RefCell<Seen>) -> Harness<'a> {
    Harness::builder()
        .with_size(vec2(980.0, 1800.0))
        .allow_missing_glyphs()
        .with_context_setup(crate::theme::install)
        .build_ui(move |ui| {
            let mut s = seen.borrow_mut();
            let Seen { settings, view, ended, collapsed } = &mut *s;
            match panel::ui(ui, data, settings, view) {
                Some(Act::End(ids)) => ended.extend(ids),
                Some(Act::Collapse) => *collapsed = true,
                None => {}
            }
        })
}

/// 단추를 누를 때 창 옮기기가 함께 시작되면 Windows가 마우스를 가져가 눌리지 않는다.
#[test]
fn 윗막대의_단추는_창을_끌지_않는다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    // `click()`은 누르기와 떼기를 한 프레임에 보내 실제와 다르다. 따로 보낸다.
    let drags = |h: &mut Harness<'_>, at: Pos2, by: f32| {
        h.hover_at(at);
        h.step();
        h.drag_at(at);
        h.step();
        let drag = |h: &Harness<'_>| {
            h.output().viewport_output.values().any(|v| v.commands.contains(&ViewportCommand::StartDrag))
        };
        let mut found = drag(h);
        h.hover_at(at + vec2(by, 0.0));
        h.step();
        found |= drag(h);
        h.drop_at(at);
        h.step();
        found
    };
    for name in ["설정", "작게 접기"] {
        let at = h.get_by_label(name).rect().center();
        assert!(!drags(&mut h, at, 0.0), "{name}");
    }
    assert!(drags(&mut h, pos2(200.0, 24.0), 30.0));
}

fn press(h: &mut Harness<'_>, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

#[test]
fn 줄을_열어_한_번_더_확인한_뒤에만_종료한다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "shop api");
    assert!(seen.borrow().view.open.is_some());
    press(&mut h, "종료");
    assert!(seen.borrow().ended.is_empty());
    press(&mut h, "취소");
    press(&mut h, "종료");
    press(&mut h, "강제 종료");
    assert_eq!(seen.borrow().ended, [ProcId { pid: 103, created: 7 }]);
}

#[test]
fn 클로드_세션과_시스템에는_종료_단추가_없다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    for name in ["claude", "Windows"] {
        press(&mut h, name);
        assert_eq!(seen.borrow().view.open.as_ref().map(Key::title).as_deref(), Some(name));
        assert!(h.query_by_label("종료").is_none(), "{name}");
    }
}

#[test]
fn 거르고_정렬한다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    // 평소보다 늘어난 것이 앱보다 위에 온다.
    assert!(h.get_by_label("shop api").rect().top() < h.get_by_label("Browser").rect().top());
    press(&mut h, "CPU순");
    assert_eq!(seen.borrow().view.sort, Sort::Cpu);
    press(&mut h, "앱");
    assert!(h.query_by_label("shop api").is_none());
    assert!(h.query_by_label("Browser").is_some());
}

#[test]
fn 자리_비움_요약은_확인하면_넘어간다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let end = data.past.unseen.as_ref().unwrap().end;
    let mut h = big(&data, &seen);
    press(&mut h, "확인");
    assert_eq!(seen.borrow().settings.seen, end);
}

#[test]
fn 그래프를_누르면_그_시각으로_가고_돌아온다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "볼 시각 고르기");
    let now = data.now.as_ref().unwrap().1;
    let at = seen.borrow().view.at.unwrap();
    assert!((now - at - 3 * 3600).abs() < 120, "{}", now - at);
    press(&mut h, "지금으로 돌아가기");
    assert_eq!(seen.borrow().view.at, None);
}

#[test]
fn 설정을_바꾸고_접는다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "설정");
    press(&mut h, "세로");
    press(&mut h, "GPU");
    press(&mut h, "클릭 통과");
    press(&mut h, "작게 접기");
    let s = seen.borrow();
    assert_eq!(s.settings.shape, Shape::Tall);
    assert!(!s.settings.show.contains(&Metric::Gpu) && s.settings.through && s.collapsed);
}

#[test]
fn 접힌_창은_모양마다_누르면_펼쳐진다() {
    let data = data();
    for (shape, _) in Shape::ALL {
        let s = Settings { shape, ..Default::default() };
        let clicked = RefCell::new(false);
        let mut h = Harness::builder()
            .with_size(vec2(1400.0, 400.0))
            .allow_missing_glyphs()
            .with_context_setup(crate::theme::install)
            .build_ui(|ui| {
                let size = widget::size(ui.painter(), &data, &s);
                assert!(size.x >= 90.0 && size.y >= 40.0 && size.x < 1400.0, "{size}");
                *clicked.borrow_mut() |= widget::ui(ui, &data, &s).clicked();
            });
        h.get_by_label_contains("크게 펼치기").click();
        h.run();
        drop(h);
        assert!(clicked.into_inner(), "{shape:?}");
    }
}

#[test]
fn 은행_보안_프로그램을_모으고_반복해서_켜지는_것을_알린다() {
    let mut data = data();
    let (at, t, frame) = data.now.take().unwrap();
    let mut frame = Frame::clone(&frame);
    frame.rows.push(row(key(Kind::App, moonlet::bank::PLACE, "IPinside"), 0.1, GB / 100, 100.0));
    data.now = Some((at, t, Arc::new(frame)));
    let mut past = Past::clone(&data.past);
    past.unseen = None;
    past.events = vec![Event {
        item: Some(key(Kind::App, "", "Lights")),
        what: What::Relaunched,
        start: t - 900,
        end: None,
        usual_hi: None,
        first: 30.0,
        peak: 30.0,
        who: Some("Helper".into()),
    }];
    data.past = Arc::new(past);
    let seen = RefCell::new(Seen::default());
    let mut h = big(&data, &seen);
    h.run();
    h.get_by_label("Lights: Helper 프로그램이 바로 꺼지고 다시 켜지기를 반복함(1분에 약 30번)");
    h.get_by_label("은행 보안 프로그램 IPinside").click();
    h.run();
    assert_eq!(seen.borrow().view.open, Some(key(Kind::App, moonlet::bank::PLACE, "IPinside")));
}
