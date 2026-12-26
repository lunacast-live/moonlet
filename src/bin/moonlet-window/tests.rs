//! 가짜 값으로 화면을 그리고 눌러 본다.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{Pos2, Vec2, ViewportCommand, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use moonlet::group::{Key, Kind, Usage};
use moonlet::pdh::Rates;
use moonlet::sample::{ProcId, Totals};
use moonlet::store::{Baseline, Event, More, Range, What};

use crate::feed::{Away, Chart, Child, DAY, Data, Frame, Open, Past, Period, Point, Row};
use crate::panel::{self, Act, By, Tab, View};
use crate::settings::{Lens, Metric, Settings, Shape};
use crate::unit::Unit;
use crate::widget;

const GB: u64 = 1 << 30;

fn key(kind: Kind, place: &str, name: &str) -> Key {
    Key { kind, place: place.into(), name: name.into() }
}

fn row(key: Key, cpu: f64, mem: u64, usual_mem: f64) -> Row {
    let pid = 100 + cpu as u32;
    let docker = key.kind == Kind::Docker;
    Row {
        usage: Usage { key, cpu, mem, procs: 1, ..Default::default() },
        usual: Some(Baseline {
            cpu: Range { lo: 0.0, hi: 60.0 },
            mem: Range { lo: usual_mem / 2.0, hi: usual_mem },
            minutes: 600,
            ..Default::default()
        }),
        procs: if docker {
            Vec::new()
        } else {
            vec![Child {
                id: ProcId { pid, created: 7 },
                name: "node.exe".into(),
                cpu,
                mem,
                io: 0.0,
                gpu: 0.0,
                vram: 0,
                ports: Vec::new(),
                priority: 8,
            }]
        },
        more: More::default(),
    }
}

fn event(item: Option<Key>, what: What, start: i64, end: Option<i64>) -> Event {
    Event { item, what, start, end, usual_hi: Some(900.0), first: 1000.0, peak: 4096.0, who: None }
}

fn data() -> Data {
    let t = moonlet::store::now();
    let grown = key(Kind::Dev, "shop/cart-0a1b2c", "api");
    let mut idle = row(key(Kind::Dev, "blog", "web Vite"), 0.0, GB, 2000.0);
    idle.procs[0].id.pid = 4242;
    idle.procs[0].priority = 6;
    idle.more = More { ports: vec![5173], started: Some(t - 9000), quiet: Some(t - 7200), containers: Vec::new() };
    let mut redis = row(key(Kind::Docker, "blog", "redis"), 0.5, GB / 50, 100.0);
    redis.more = More { ports: vec![6379], started: Some(t - 600), quiet: None, containers: vec!["abc".into()] };
    let mut session = row(key(Kind::Agent, "shop/cart-0a1b2c", "클로드 세션"), 2.0, GB, 2000.0);
    let own = Child { name: "claude.exe".into(), mem: GB * 3 / 4, ..session.procs[0].clone() };
    session.procs[0].mem = GB / 4;
    session.procs.push(own);
    let rows = vec![
        row(key(Kind::App, "", "claude"), 1.0, 2 * GB, 4000.0),
        row(key(Kind::App, "", "Browser"), 12.0, 6 * GB, 8000.0),
        row(grown.clone(), 3.0, 4 * GB, 900.0),
        session,
        row(key(Kind::System, "", "Windows"), 1.0, GB, 2000.0),
        row(key(Kind::App, moonlet::bank::PLACE, "IPinside"), 0.1, GB / 100, 100.0),
        idle,
        redis,
    ];
    let points: Vec<Point> = (0..60).map(|i| Point { t: t - 3600 + i * 60, cpu: 20.0, mem: 50.0 }).collect();
    let mut lights = event(Some(key(Kind::App, "", "Lights")), What::Relaunched, t - 900, Some(t - 60));
    lights.who = Some("Helper".into());
    lights.peak = 30.0;
    let now = event(Some(grown.clone()), What::Memory, t - 1800, None);
    let mut events = vec![now.clone(), lights];
    // 많아도 프로그램마다 한 줄이다.
    events.extend(
        (0..40).map(|i| event(Some(grown.clone()), What::Memory, t - 40_000 + i * 600, Some(t - 39_800 + i * 600))),
    );
    let frame = Frame {
        totals: Totals {
            cpu: 25.0,
            mem_used: 16 * GB,
            mem_total: 32 * GB,
            commit_used: 40 * GB,
            commit_total: 64 * GB,
        },
        rates: Rates { gpu: 5.0, disk: 3.0, net: 2_000_000.0, disk_name: "C:".into(), ..Default::default() },
        rows,
    };
    let chart = Chart {
        period: Period::Last(DAY),
        from: t - DAY,
        to: t,
        points: points.clone(),
        away: vec![(t - 7200, t - 600)],
        events,
        mean: Arc::new(vec![(key(Kind::App, "", "Browser"), 9.0, 6000.0), (grown, 2.0, 900.0)]),
    };
    let drive = |name: &str, free, total| moonlet::drive::Drive { name: name.into(), free, total };
    let past = Past {
        recording: true,
        hour: points,
        events: vec![now],
        unseen: Some(Away { start: t - 7200, end: t - 600, count: 2 }),
        last_away: Some((t - 7200, t - 600)),
        chart: Some(Arc::new(chart)),
        learned: true,
        drives: vec![drive("C:", 4 * GB, 500 * GB), drive("D:", 900 * GB, 2000 * GB)],
        ..Default::default()
    };
    let inside = Some(vec![moonlet::docker::Inner { name: "redis-server".into(), mem: GB / 60 }]);
    Data {
        now: Some((Instant::now(), t, Arc::new(frame))),
        past: Arc::new(past),
        inside: Some(Arc::new((key(Kind::Docker, "blog", "redis"), inside))),
    }
}

#[derive(Default)]
struct Seen {
    settings: Settings,
    view: View,
    ended: Vec<ProcId>,
    slowed: Vec<(ProcId, bool)>,
    stopped: Vec<String>,
    browsed: Vec<u16>,
    collapsed: bool,
}

fn big<'a>(data: &'a Data, seen: &'a RefCell<Seen>) -> Harness<'a> {
    sized(data, seen, vec2(980.0, 860.0))
}

/// 하는 일로 묶어 본다.
fn work() -> RefCell<Seen> {
    RefCell::new(Seen { settings: Settings { lens: Lens::Work, ..Default::default() }, ..Default::default() })
}

fn sized<'a>(data: &'a Data, seen: &'a RefCell<Seen>, size: Vec2) -> Harness<'a> {
    Harness::builder().with_size(size).allow_missing_glyphs().with_context_setup(crate::theme::install).build_ui(
        move |ui| {
            let mut s = seen.borrow_mut();
            let Seen { settings, view, ended, slowed, stopped, browsed, collapsed } = &mut *s;
            match panel::ui(ui, data, settings, view) {
                Some(Act::End(ids)) => ended.extend(ids),
                Some(Act::Slow(ids, on)) => slowed.extend(ids.into_iter().map(|id| (id, on))),
                Some(Act::Stop(_, ids)) => stopped.extend(ids),
                Some(Act::Browse(port)) => browsed.push(port),
                Some(Act::Collapse) => *collapsed = true,
                None => {}
            }
        },
    )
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
    for name in ["설정", "작게 접기", "개발"] {
        let at = h.get_by_label(name).rect().center();
        assert!(!drags(&mut h, at, 0.0), "{name}");
    }
    assert!(drags(&mut h, pos2(600.0, 24.0), 30.0));
}

fn press(h: &mut Harness<'_>, label: &str) {
    h.get_by_label(label).click();
    h.run();
}

fn escape(h: &mut Harness<'_>) {
    h.key_press(eframe::egui::Key::Escape);
    h.run();
}

/// 이름 뒤의 값은 조금씩 바뀔 수 있어 앞부분으로 찾는다.
fn tile<'a>(h: &'a Harness<'_>, name: &'a str) -> egui_kittest::Node<'a> {
    h.get_all_by_label_contains(name).find(|n| n.accesskit_node().label().is_some_and(|l| l.contains('%'))).unwrap()
}

#[test]
fn 많이_쓰는_것이_큰_조각이고_누르면_옆에_열린다() {
    let (data, seen) = (data(), work());
    let mut h = big(&data, &seen);
    let area = |h: &Harness<'_>, name| tile(h, name).rect().area();
    assert!(area(&h, "Browser ") > area(&h, "클로드 ") * 2.0);
    // 이름을 모르는 CPU도 숨기지 않는다.
    assert!(area(&h, "금방 꺼진 것들 ") > 1000.0);
    tile(&h, "클로드 ").click();
    h.run();
    assert_eq!(seen.borrow().view.open, Some(Open::Unit(Unit::Claude)));
    // 단위 안의 묶음을 열었다가 돌아온다.
    press(&mut h, "shop/cart-0a1b2c 클로드 세션 열기");
    assert_eq!(seen.borrow().view.open, Some(Open::Item(key(Kind::Agent, "shop/cart-0a1b2c", "클로드 세션"))));
    press(&mut h, "뒤로");
    assert!(matches!(seen.borrow().view.open, Some(Open::Unit(_))));
    escape(&mut h);
    assert_eq!(seen.borrow().view.open, None);
    press(&mut h, "메모리");
    assert_eq!(seen.borrow().view.by, By::Mem);
    assert!(h.query_by_label("Browser 6.0GB").is_some());
}

#[test]
fn 클로드에는_앱과_모든_세션이_들고_프로그램_밖의_메모리는_따로_보인다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "메모리");
    // 앱 2GB와 세션의 claude.exe 0.75GB. 세션이 켠 node.exe는 Node.js에 든다.
    h.get_by_label("클로드 2.8GB");
    h.get_by_label("Node.js 5.2GB");
    h.get_by_label("Windows 1.0GB");
    assert!(h.query_by_label_contains("프로그램 밖에서 쓰는 메모리").is_some());
    press(&mut h, "개발 작업별");
    assert_eq!(seen.borrow().settings.lens, Lens::Work);
    h.get_by_label("클로드 3.0GB");
}

#[test]
fn 자리가_되면_옆_칸이_아무것도_가리지_않는다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    tile(&h, "Windows ").click();
    h.run();
    let side = 980.0 - 340.0;
    for name in ["Browser ", "Node.js ", "클로드 "] {
        assert!(tile(&h, name).rect().right() < side, "{name}");
    }
    // 묶는 방법도 가려지지 않는다.
    press(&mut h, "개발 작업별");
    assert_eq!(seen.borrow().view.open, None);
}

#[test]
fn 표에서_클로드를_펼치면_앱과_세션이_나온다() {
    let (data, seen) = (data(), work());
    let mut h = big(&data, &seen);
    press(&mut h, "전체");
    let session = "shop/cart-0a1b2c 클로드 세션";
    assert!(h.query_by_label(session).is_none());
    press(&mut h, "클로드 펼치기");
    assert!(seen.borrow().view.open.is_none());
    assert!(h.get_by_label(session).rect().top() > h.get_by_label("클로드").rect().top());
    press(&mut h, "클로드 접기");
    assert!(h.query_by_label(session).is_none());
}

#[test]
fn 여러_곳의_것이_섞인_묶음은_한꺼번에_끄지_못한다() {
    for lens in [Lens::Program, Lens::Work] {
        let (data, seen) = (data(), work());
        seen.borrow_mut().settings.lens = lens;
        let mut h = big(&data, &seen);
        let name = if lens == Lens::Program { "Node.js " } else { "개발 서버 " };
        seen.borrow_mut().view.by = By::Mem;
        h.run();
        h.get_all_by_label_contains(name).next().unwrap().click();
        h.run();
        assert!(seen.borrow().view.open.is_some(), "{name}");
        assert!(h.query_by_label("끄기").is_none(), "{name}");
    }
}

#[test]
fn 드라이브는_남은_공간과_전체_크기를_함께_보인다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let h = big(&data, &seen);
    h.get_by_label("C: 4GB 남음 / 500GB");
    h.get_by_label("D: 900GB 남음 / 2.0TB");
}

#[test]
fn 한_번_더_확인한_뒤에만_끄고_클로드_세션은_남긴다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "개발");
    press(&mut h, "cart 끄기");
    assert!(seen.borrow().ended.is_empty());
    press(&mut h, "취소");
    press(&mut h, "끄기");
    press(&mut h, "바로 끄기");
    // 같은 worktree의 클로드 세션(pid 102)은 들어가지 않는다.
    assert_eq!(seen.borrow().ended, [ProcId { pid: 103, created: 7 }]);
}

#[test]
fn 클로드와_시스템과_은행_프로그램에는_끄기_단추가_없다() {
    let (data, seen) = (data(), work());
    let mut h = big(&data, &seen);
    press(&mut h, "전체");
    press(&mut h, "클로드 펼치기");
    for name in ["클로드", "shop/cart-0a1b2c 클로드 세션", "Windows", "은행 보안 프로그램 IPinside"] {
        press(&mut h, name);
        assert!(seen.borrow().view.open.is_some(), "{name}");
        assert!(h.query_by_label("끄기").is_none(), "{name}");
        press(&mut h, "닫기");
    }
    press(&mut h, "Browser");
    assert!(h.query_by_label("끄기").is_some());
}

#[test]
fn 거르고_정렬한다() {
    let (data, seen) = (data(), work());
    let mut h = big(&data, &seen);
    press(&mut h, "전체");
    let above = |h: &Harness<'_>, a, b| h.get_by_label(a).rect().top() < h.get_by_label(b).rect().top();
    assert!(above(&h, "shop/cart-0a1b2c api", "blog web Vite"));
    assert!(above(&h, "blog redis", "blog web Vite"));
    press(&mut h, "메모리순");
    assert_eq!(seen.borrow().view.sort, By::Mem);
    assert!(above(&h, "blog web Vite", "blog redis"));
    press(&mut h, "은행 보안");
    assert!(h.query_by_label("Browser").is_none());
    assert!(h.query_by_label("은행 보안 프로그램 IPinside").is_some());
}

#[test]
fn 이름과_포트와_pid로_찾고_esc로_끝낸다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "전체");
    for (word, found) in [("5173", "blog web Vite"), ("4242", "blog web Vite"), ("REDIS", "blog redis")] {
        h.get_by_label("찾기").focus();
        h.run();
        h.get_by_label("찾기").type_text(word);
        h.run();
        assert_eq!(seen.borrow().view.search, word);
        assert!(h.query_by_label(found).is_some(), "{word}");
        assert!(h.query_by_label("Browser").is_none(), "{word}");
        escape(&mut h);
        assert!(seen.borrow().view.search.is_empty() && !seen.borrow().collapsed);
        assert!(h.query_by_label("Browser").is_some());
    }
}

#[test]
fn 자리를_비웠다_돌아오면_그동안의_일부터_보인다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let away = data.past.unseen.unwrap();
    let mut h = big(&data, &seen);
    press(&mut h, "지난 일");
    assert_eq!(seen.borrow().settings.seen, away.end);
    assert_eq!(seen.borrow().view.period, Period::Away(away.start, away.end));
    press(&mut h, "6시간");
    assert_eq!(seen.borrow().view.period, Period::Last(6 * 3600));
    // 이미 확인했어도 다시 고를 수 있다.
    press(&mut h, "자리 비운 동안");
    assert_eq!(seen.borrow().view.period, Period::Away(away.start, away.end));
}

#[test]
fn 일이_많아도_프로그램마다_한_줄이다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "지난 일");
    assert_eq!(h.get_all_by_label("cart").count(), 1);
    press(&mut h, "Lights");
    assert_eq!(seen.borrow().view.lane, Some(Unit::App("Lights".into())));
    press(&mut h, "Lights");
    assert_eq!(seen.borrow().view.lane, None);
}

#[test]
fn 그래프를_누르면_그_시각이_골라지고_esc로_풀린다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "지난 일");
    press(&mut h, "볼 시각 고르기");
    let now = data.now.as_ref().unwrap().1;
    let at = seen.borrow().view.at.unwrap();
    assert!((now - at - 12 * 3600).abs() < 300, "{}", now - at);
    escape(&mut h);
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
fn 우선순위를_낮추고_되돌린다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "개발");
    press(&mut h, "cart");
    press(&mut h, "우선순위 낮추기");
    press(&mut h, "닫기");
    press(&mut h, "blog");
    press(&mut h, "우선순위 되돌리기");
    let id = |pid| ProcId { pid, created: 7 };
    assert_eq!(seen.borrow().slowed, [(id(103), true), (id(4242), false)]);
}

#[test]
fn 컨테이너는_한_번_더_확인한_뒤에_멈춘다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "개발");
    press(&mut h, "redis 멈추기");
    assert!(seen.borrow().stopped.is_empty());
    assert!(h.query_by_label("우선순위 낮추기").is_none());
    press(&mut h, "멈추기");
    assert_eq!(seen.borrow().stopped, ["abc"]);
}

#[test]
fn 포트를_누르면_브라우저로_연다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    let mut h = big(&data, &seen);
    press(&mut h, "개발");
    press(&mut h, "5173 열기");
    assert_eq!(seen.borrow().browsed, [5173]);
    assert!(seen.borrow().view.open.is_none());
}

#[test]
fn 작은_창에서도_모든_탭이_그려진다() {
    let (data, seen) = (data(), RefCell::new(Seen::default()));
    for size in [vec2(420.0, 300.0), vec2(1900.0, 1200.0)] {
        let mut h = sized(&data, &seen, size);
        for tab in [Tab::Past, Tab::Dev, Tab::All, Tab::Now] {
            seen.borrow_mut().view.tab = tab;
            h.run();
        }
    }
}

#[test]
fn 줄을_열어_둔_동안에는_순서가_바뀌지_않는다() {
    let (before, mut after, seen) = (data(), data(), work());
    let (at, t, frame) = after.now.take().unwrap();
    let mut frame = Frame::clone(&frame);
    frame.rows.iter_mut().find(|r| r.usage.key.name == "web Vite").unwrap().usage.cpu = 90.0;
    after.now = Some((at, t, Arc::new(frame)));
    let first = |h: &Harness<'_>| {
        h.get_by_label("shop/cart-0a1b2c api").rect().top() < h.get_by_label("blog web Vite").rect().top()
    };
    let mut h = big(&before, &seen);
    press(&mut h, "전체");
    press(&mut h, "shop/cart-0a1b2c api");
    assert!(first(&h));
    drop(h);
    let mut h = big(&after, &seen);
    h.run();
    assert!(first(&h));
    press(&mut h, "닫기");
    // 고르는 중이 아니게 마우스를 치운다.
    h.hover_at(pos2(700.0, 24.0));
    h.run();
    h.run();
    assert!(!first(&h));
}

#[test]
fn 계속되는_일은_지금_탭에_남아_있고_누르면_기록이_열린다() {
    let (mut data, seen) = (data(), RefCell::new(Seen::default()));
    let t = moonlet::store::now();
    let past = Arc::make_mut(&mut data.past);
    // CPU를 거의 쓰지 않아 지도에는 나오지 않는다.
    past.events.push(event(Some(key(Kind::App, "", "Lights")), What::Relaunched, t - 900, None));
    let mut h = big(&data, &seen);
    press(&mut h, "Lights: 계속 꺼졌다 켜짐");
    assert_eq!((seen.borrow().view.tab, seen.borrow().view.period), (Tab::Past, Period::Last(DAY)));
    assert_eq!(seen.borrow().view.lane, Some(Unit::App("Lights".into())));
    // 자리 비운 동안의 일은 아직 보지 않은 채로 둔다.
    assert_eq!(seen.borrow().settings.seen, 0);
}

#[test]
fn 계속되는_일이_많아도_지도를_밀어내지_않는다() {
    let (mut data, seen) = (data(), RefCell::new(Seen::default()));
    let t = moonlet::store::now();
    let many = (0..30).map(|i| event(Some(key(Kind::App, "", &format!("App{i}"))), What::Relaunched, t - 900, None));
    Arc::make_mut(&mut data.past).events = many.collect();
    let mut h = big(&data, &seen);
    assert!(h.get_by_label("CPU").rect().top() < 170.0);
    h.get_by_label_contains("그 밖에: ").click();
    h.run();
    assert_eq!((seen.borrow().view.tab, seen.borrow().view.lane.clone()), (Tab::Past, None));
}

#[test]
fn 접힌_창에서_알린_것을_누르면_그_기록으로_간다() {
    let data = data();
    for (shape, _) in Shape::ALL {
        let s = Settings { shape, ..Default::default() };
        let went = RefCell::new(Vec::new());
        let mut h = Harness::builder()
            .with_size(vec2(1400.0, 400.0))
            .allow_missing_glyphs()
            .with_context_setup(crate::theme::install)
            .build_ui(|ui| {
                let (r, go) = widget::ui(ui, &data, &s);
                assert!(go.is_none() || r.clicked());
                went.borrow_mut().extend(go);
            });
        let names: Vec<String> = h
            .get_all_by_label_contains("기록 보기")
            .filter_map(|n| n.accesskit_node().label().map(|l| l.to_string()))
            .collect();
        for name in &names {
            h.get_by_label(name).click();
            h.run();
        }
        drop(h);
        let cart = Unit::Place("shop/cart-0a1b2c".into());
        assert_eq!(went.into_inner(), [widget::Go::Event(cart), widget::Go::Away], "{shape:?} {names:?}");
    }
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
                *clicked.borrow_mut() |= widget::ui(ui, &data, &s).0.clicked();
            });
        h.get_by_label_contains("크게 펼치기").click();
        h.run();
        drop(h);
        assert!(clicked.into_inner(), "{shape:?}");
    }
}
