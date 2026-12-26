//! 화면. 접힌 창과 펼친 창을 한 창이 오간다.
#![windows_subsystem = "windows"]

mod feed;
mod icon;
mod panel;
mod platform;
mod settings;
#[cfg(test)]
mod tests;
mod theme;
mod unit;
mod widget;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use eframe::egui::{self, ViewportBuilder, ViewportCommand, WindowLevel, vec2};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use moonlet::docker;
use moonlet::store;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use feed::{Feed, Want};
use panel::{Act, Tab, View};
use platform::Window;
use settings::Settings;
use widget::Go;

/// 펼친 창의 처음 크기(배율을 곱하기 전).
const BIG: [f32; 2] = [980.0, 860.0];
const LOG: &str = "window.log";

fn main() {
    if let Err(e) = start() {
        store::log(LOG, &format!("{e:#}"));
    }
}

fn start() -> Result<()> {
    let dir = store::folder()?;
    std::fs::create_dir_all(&dir)?;
    let lock = std::fs::File::create(dir.join("window.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title("Moonlet")
            .with_inner_size([236.0, 200.0])
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(true)
            .with_icon(egui::IconData { rgba: moon(64), width: 64, height: 64 }),
        ..Default::default()
    };
    eframe::run_native("Moonlet", options, Box::new(|cc| Ok(Box::new(App::new(cc)?))))
        .map_err(|e| anyhow::anyhow!("창을 열지 못했습니다: {e}"))
}

/// 트레이와 단축키로 온 명령.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Command {
    Fold,
    Through,
    Hide,
    Quit,
}

struct App {
    window: Window,
    feed: Feed,
    want: Want,
    settings: Settings,
    saved: Settings,
    saved_at: Instant,
    /// 창에 마지막으로 알린 항상 위, 클릭 통과.
    applied: Option<(bool, bool)>,
    view: View,
    big: bool,
    /// 켠 뒤 저장된 자리로 한 번 옮겼다.
    placed: bool,
    hidden: bool,
    quitting: bool,
    commands: Receiver<Command>,
    /// 오래 걸리는 일의 결과.
    said: (Sender<String>, Receiver<String>),
    tray: Option<Tray>,
    _keys: Option<GlobalHotKeyManager>,
}

struct Tray {
    _icon: TrayIcon,
    through: CheckMenuItem,
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Result<Self> {
        let RawWindowHandle::Win32(handle) = cc.window_handle()?.as_raw() else {
            anyhow::bail!("Windows 창이 아닙니다");
        };
        let window = Window::prepare(handle.hwnd.get());
        theme::install(&cc.egui_ctx);
        let settings = Settings::load();
        let mut view = View::default();
        let want = view.want(false, settings.seen);
        let feed = Feed::start(cc.egui_ctx.clone(), want.clone())?;

        let (send, commands) = channel();
        let tray = Tray::new(&cc.egui_ctx, &send).inspect_err(|e| store::log(LOG, &format!("{e:#}"))).ok();
        let keys = match keys(&cc.egui_ctx, send) {
            Ok(k) => Some(k),
            Err(e) => {
                view.notice =
                    Some("다른 프로그램이 쓰고 있어 단축키를 등록하지 못했습니다. 트레이 메뉴를 써 주세요.".into());
                store::log(LOG, &format!("{e:#}"));
                None
            }
        };
        Ok(Self {
            window,
            feed,
            want,
            saved: settings.clone(),
            settings,
            saved_at: Instant::now(),
            applied: None,
            view,
            big: false,
            placed: false,
            hidden: false,
            quitting: false,
            commands,
            said: channel(),
            tray,
            _keys: keys,
        })
    }

    fn command(&mut self, ctx: &egui::Context, c: Command) {
        match c {
            Command::Fold if self.hidden => self.hide(ctx, false),
            Command::Fold => self.fold(ctx, !self.big),
            Command::Through => self.settings.through = !self.settings.through,
            Command::Hide => self.hide(ctx, !self.hidden),
            Command::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn stop(&mut self, ctx: &egui::Context, name: String, ids: Vec<String>) {
        self.view.notice = Some(format!("{name} 컨테이너를 멈추는 중입니다."));
        let (send, ctx) = (self.said.0.clone(), ctx.clone());
        std::thread::spawn(move || {
            let said = match docker::stop(&ids) {
                Ok(n) if n == ids.len() => format!("{name} 컨테이너를 멈췄습니다."),
                Ok(_) => format!("{name} 컨테이너가 1분 안에 멈추지 않았거나 이미 없습니다."),
                Err(e) => {
                    store::log(LOG, &format!("{e:#}"));
                    "도커가 응답하지 않아 멈추지 못했습니다.".into()
                }
            };
            let _ = send.send(said);
            ctx.request_repaint();
        });
    }

    fn hide(&mut self, ctx: &egui::Context, on: bool) {
        self.hidden = on;
        ctx.send_viewport_cmd(ViewportCommand::Visible(!on));
    }

    fn fold(&mut self, ctx: &egui::Context, big: bool) {
        if self.big == big {
            return;
        }
        let (Some(now), Some(area)) = (self.window.bounds(), self.window.work_area()) else {
            return;
        };
        self.big = big;
        self.window.as_widget(!big);
        if big {
            self.settings.at = Some(now);
            let scale = ctx.pixels_per_point();
            let size = self.settings.big.unwrap_or(BIG.map(|v| (v * scale) as i32));
            self.window.place(platform::resized(now, size, area));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        } else {
            self.settings.big = Some([now[2], now[3]]);
            self.view = self.view.closed();
            if let Some(at) = self.settings.at {
                self.window.place(at);
            }
        }
        ctx.request_repaint();
    }

    /// 접힌 창을 내용에 맞는 크기로, 사용자가 둔 자리에 둔다.
    fn fit(&mut self, ui: &egui::Ui, data: &feed::Data) {
        let size = widget::size(ui.painter(), data, &self.settings) * ui.ctx().pixels_per_point();
        let size = [size.x.round() as i32, size.y.round() as i32];
        let Some(now) = self.window.bounds() else {
            return;
        };
        let to = match self.settings.at {
            // 끌어서 옮기는 중에는 자리를 따라가기만 한다.
            // 원격 접속으로 화면이 작아졌으면 안으로 다시 들인다.
            Some(_) if self.placed && [now[2], now[3]] == size && platform::on_screen(now) => {
                self.settings.at = Some(now);
                return;
            }
            Some(at) => {
                let Some(area) = platform::area_at(at[0] + at[2] / 2, at[1] + at[3] / 2) else { return };
                platform::resized(at, size, area)
            }
            None => {
                // 오른쪽 위는 다른 창의 닫기 단추를 가린다.
                let Some([ax, ay, aw, ah]) = platform::primary_area() else {
                    return;
                };
                [ax + aw - size[0] - 24, ay + ah - size[1] - 24, size[0], size[1]]
            }
        };
        self.placed = true;
        self.settings.at = Some(to);
        self.window.place(to);
    }

    fn apply(&mut self, ctx: &egui::Context) {
        let through = self.settings.through && !self.big;
        let new = (self.settings.topmost && !self.big, through);
        if self.applied == Some(new) {
            return;
        }
        self.applied = Some(new);
        let level = if new.0 { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
        ctx.send_viewport_cmd(ViewportCommand::MousePassthrough(through));
    }

    fn save(&mut self, now: bool) {
        if self.settings == self.saved || (!now && self.saved_at.elapsed() < Duration::from_secs(2)) {
            return;
        }
        if let Err(e) = self.settings.save() {
            store::log(LOG, &format!("{e:#}"));
        }
        self.saved = self.settings.clone();
        self.saved_at = Instant::now();
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        while let Ok(c) = self.commands.try_recv() {
            self.command(ctx, c);
        }
        while let Ok(s) = self.said.1.try_recv() {
            self.view.notice = Some(s);
        }
        if ctx.input(|i| i.viewport().close_requested()) && self.big && !self.quitting {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.fold(ctx, false);
        }
        if let Some(t) = &self.tray
            && t.through.is_checked() != self.settings.through
        {
            t.through.set_checked(self.settings.through);
        }
        self.apply(ctx);
        self.save(false);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let data = self.feed.data();
        if self.big {
            match panel::ui(ui, &data, &mut self.settings, &mut self.view) {
                Some(Act::Collapse) => self.fold(&ctx, false),
                Some(Act::End(ids)) => {
                    let done = platform::end(&ids);
                    self.view.notice = Some(match ids.len() - done {
                        0 => format!("프로세스 {done}개를 끝냈습니다."),
                        left => format!("{done}개를 끝냈고, {left}개는 이미 끝났거나 권한이 없어 끝내지 못했습니다."),
                    });
                }
                Some(Act::Slow(ids, on)) => {
                    let done = platform::slow(&ids, on);
                    self.view.notice = Some(match (done, on) {
                        (0, _) => "바꾼 것이 없습니다. 이미 끝났거나 권한이 없습니다.".into(),
                        (n, true) => format!("프로세스 {n}개가 다른 프로그램에 CPU를 양보합니다."),
                        (n, false) => format!("프로세스 {n}개를 보통 우선순위로 되돌렸습니다."),
                    });
                }
                Some(Act::Stop(name, ids)) => self.stop(&ctx, name, ids),
                Some(Act::Browse(port)) => platform::browse(port),
                None if ctx.input(|i| i.key_pressed(egui::Key::Escape)) => self.fold(&ctx, false),
                None => {}
            }
        } else {
            self.fit(ui, &data);
            let (r, go) = widget::ui(ui, &data, &self.settings);
            if r.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            } else if r.clicked() {
                self.fold(&ctx, true);
                match go {
                    Some(Go::Event(unit)) => self.view.reveal(Some(unit)),
                    Some(Go::Away) => self.view.go(Tab::Past, &data, &mut self.settings),
                    None => {}
                }
            }
        }
        let want = self.view.want(self.big, self.settings.seen);
        if want != self.want {
            self.feed.want(&want);
            self.want = want;
        }
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        // 창보다 먼저 없애야 끝날 때 멈추지 않는다.
        self.tray = None;
        self.save(true);
    }
}

fn keys(ctx: &egui::Context, send: Sender<Command>) -> Result<GlobalHotKeyManager> {
    let both = Some(Modifiers::CONTROL | Modifiers::ALT);
    let (fold, through) = (HotKey::new(both, Code::KeyM), HotKey::new(both, Code::KeyN));
    let manager = GlobalHotKeyManager::new()?;
    manager.register(fold).context("Ctrl+Alt+M")?;
    manager.register(through).context("Ctrl+Alt+N")?;
    let (ctx, fold, through) = (ctx.clone(), fold.id(), through.id());
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state != HotKeyState::Pressed {
            return;
        }
        let c = [(fold, Command::Fold), (through, Command::Through)].into_iter().find(|(id, _)| *id == e.id);
        if let Some((_, c)) = c {
            let _ = send.send(c);
            ctx.request_repaint();
        }
    }));
    Ok(manager)
}

impl Tray {
    fn new(ctx: &egui::Context, send: &Sender<Command>) -> Result<Self> {
        let fold = MenuItem::new("펼치기 / 접기\tCtrl+Alt+M", true, None);
        let through = CheckMenuItem::new("클릭 통과\tCtrl+Alt+N", true, false, None);
        let hide = MenuItem::new("숨기기 / 보이기", true, None);
        let quit = MenuItem::new("화면 끄기(기록은 계속)", true, None);
        let menu = Menu::new();
        menu.append_items(&[&fold, &through, &hide, &PredefinedMenuItem::separator(), &quit])?;
        let ids = [
            (fold.id().clone(), Command::Fold),
            (through.id().clone(), Command::Through),
            (hide.id().clone(), Command::Hide),
            (quit.id().clone(), Command::Quit),
        ];
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Moonlet")
            .with_icon(Icon::from_rgba(moon(32), 32, 32)?)
            .build()?;

        let (c, s) = (ctx.clone(), send.clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
            if let Some((_, command)) = ids.iter().find(|(id, _)| *id == e.id) {
                let _ = s.send(*command);
                c.request_repaint();
            }
        })));
        let (c, s) = (ctx.clone(), send.clone());
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            let up = MouseButtonState::Up;
            if matches!(e, TrayIconEvent::Click { button: MouseButton::Left, button_state, .. } if button_state == up) {
                let _ = s.send(Command::Fold);
                c.request_repaint();
            }
        }));
        Ok(Self { _icon: icon, through })
    }
}

/// 초승달 아이콘.
fn moon(size: u32) -> Vec<u8> {
    const FINE: u32 = 4;
    let n = (size * FINE) as f32;
    let inside = |x: f32, y: f32, c: (f32, f32), r: f32| (vec2(x, y) / n - vec2(c.0, c.1)).length() < r;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let dots = (0..FINE * FINE).filter(|i| {
                let (px, py) = ((x * FINE + i % FINE) as f32 + 0.5, (y * FINE + i / FINE) as f32 + 0.5);
                inside(px, py, (0.48, 0.5), 0.44) && !inside(px, py, (0.68, 0.38), 0.36)
            });
            out.extend([232, 238, 250, (dots.count() as u32 * 255 / (FINE * FINE)) as u8]);
        }
    }
    out
}
