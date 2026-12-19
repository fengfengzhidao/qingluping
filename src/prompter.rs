use crate::{Panel, desktop};
use slint::{ComponentHandle, PhysicalPosition};
use std::time::Duration;
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

slint::slint! {
    #[edition = "1.19"]
    import { ScrollView } from "std-widgets.slint";
    component Control inherits Rectangle {
        in property<string> label;
        in property<bool> active;
        callback clicked();
        height: 30px; border-radius: 5px;
        background: tap.pressed ? #38618c : tap.has-hover ? #36516d : active ? #20578b : #26394f;
        Text { text: root.label; font-size: 14px; color: root.active ? #bde5ff : white; horizontal-alignment: center; vertical-alignment: center; }
        tap := TouchArea { mouse-cursor: pointer; clicked => { root.clicked(); } }
    }
    export component Prompter inherits Window {
        title: "轻录屏 · 提词器"; no-frame: true; always-on-top: true;
        width: 540px; height: 282px; default-font-family: "Microsoft YaHei UI";
        background: transparent;
        in property<bool> protected-window;
        in property<bool> running;
        in-out property<bool> follow: true;
        in-out property<int> speed: 15;
        in-out property<string> script;
        private property<length> scroll-y;
        out property<length> offset: -root.scroll-y;
        callback drag(float, float);
        callback dismiss();
        function advance(distance: float) {
            root.scroll-y = -min(root.offset + distance * 1px, root.limit);
        }
        private property<length> limit: max(0px, view.content-height - view.visible-height);
        changed limit => { root.advance(0); }
        function rewind() {
            editor.set-selection-offsets(0, 0);
            root.scroll-y = 0px;
        }
        function paste-script() {
            editor.focus();
            editor.paste();
            root.rewind();
        }
        Timer {
            interval: 20ms;
            running: root.running && root.follow && root.protected-window && root.offset < root.limit;
            triggered => { root.advance(root.speed * 0.02); }
        }
        Rectangle {
            visible: root.protected-window;
            background: #101c2c;
            Rectangle {
                y: 0px; height: 42px; background: #1a2a40;
                Text { x: 16px; text: "提词器"; font-size: 15px; font-weight: 600; color: white; vertical-alignment: center; }
                Text { x: 82px; text: root.running && root.follow ? (root.offset >= root.limit ? "已到末尾" : "滚动中") : "拖动此处移动"; font-size: 13px; color: #9cc8ef; vertical-alignment: center; }
                TouchArea {
                    mouse-cursor: move;
                    moved => {
                        if self.pressed {
                            root.drag((self.mouse-x - self.pressed-x) / 1px, (self.mouse-y - self.pressed-y) / 1px);
                        }
                    }
                }
                Control { x: parent.width - 108px; y: 6px; width: 58px; label: "粘贴"; clicked => { root.paste-script(); } }
                Control { x: parent.width - 42px; y: 6px; width: 32px; label: "×"; clicked => { root.dismiss(); } }
            }
            view := ScrollView {
                x: 18px; y: 52px; width: parent.width - 30px; height: 168px;
                content-width: self.visible-width;
                content-height: max(self.visible-height, editor.preferred-height);
                content-y <=> root.scroll-y;
                editor := TextInput {
                    text <=> root.script;
                    color: white; font-size: 26px; wrap: word-wrap; single-line: false;
                    page-height: view.visible-height;
                    key-pressed(e) => {
                        if e.modifiers.control && (e.text == "v" || e.text == "V") {
                            root.paste-script();
                            return accept;
                        }
                        return reject;
                    }
                    cursor-position-changed(p) => {
                        if p.y < root.offset || p.y > root.offset + view.visible-height - 36px {
                            root.scroll-y = -clamp(p.y - view.visible-height + 36px, 0px, root.limit);
                        }
                    }
                }
            }
            if root.script == "": Text { x: 19px; y: 56px; text: "点击这里，按 Ctrl + V 粘贴文稿"; font-size: 22px; color: #98aec6; }
            HorizontalLayout {
                x: 14px; y: 236px; width: parent.width - 28px; height: 30px; spacing: 8px;
                Control { width: 136px; label: root.follow ? "跟随录制滚动  开" : "跟随录制滚动  关"; active: root.follow; clicked => { root.follow = !root.follow; } }
                Control { width: 72px; label: "回到开头"; clicked => { root.rewind(); } }
                Rectangle { horizontal-stretch: 1; }
                Text { text: "速度"; color: #cddaea; font-size: 14px; vertical-alignment: center; }
                Control { width: 34px; label: "−"; clicked => { root.speed = max(5, root.speed - 5); } }
                Text { width: 82px; text: root.speed + " 像素/秒"; color: white; font-size: 14px; horizontal-alignment: center; vertical-alignment: center; }
                Control { width: 34px; label: "＋"; clicked => { root.speed = min(150, root.speed + 5); } }
            }
        }
    }
}

pub fn ready_to_scroll(recorded_seconds: u64) -> bool {
    recorded_seconds >= 5
}

pub fn setup() -> Result<Prompter, slint::PlatformError> {
    let d = Prompter::new()?;
    let weak = d.as_weak();
    d.on_drag(move |dx, dy| {
        if let Some(d) = weak.upgrade() {
            let w = d.window();
            let pos = w.position();
            let scale = w.scale_factor();
            w.set_position(PhysicalPosition::new(
                pos.x + (dx * scale).round() as i32,
                pos.y + (dy * scale).round() as i32,
            ));
        }
    });
    let weak = d.as_weak();
    d.on_dismiss(move || {
        if let Some(d) = weak.upgrade()
            && d.window().is_visible()
        {
            let _ = d.hide();
            d.set_protected_window(false);
        }
    });
    let weak = d.as_weak();
    d.window().on_close_requested(move || {
        if let Some(d) = weak.upgrade() {
            d.invoke_dismiss();
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
    Ok(d)
}

fn excluded(h: windows_sys::Win32::Foundation::HWND) -> bool {
    let mut affinity = 0;
    unsafe { GetWindowDisplayAffinity(h, &mut affinity) != 0 && affinity == WDA_EXCLUDEFROMCAPTURE }
}

pub fn verify(d: &Prompter, panel: &Panel) {
    if d.get_protected_window() && !desktop::panel_handle(d).is_some_and(excluded) {
        d.invoke_dismiss();
        panel.set_info("捕获排除已失效，已隐藏提词器".into());
    }
}

pub fn toggle(d: &Prompter, panel: &Panel) {
    if d.window().is_visible() {
        d.invoke_dismiss();
        return;
    }
    let pos = d.window().position();
    let first = desktop::panel_handle(d).is_none();
    d.set_protected_window(false);
    // Winit may create a new HWND on show. Keep even the empty surface off-screen
    // until Windows confirms exclusion on this exact handle.
    d.window()
        .set_position(PhysicalPosition::new(-30000, -30000));
    if d.show().is_err() {
        panel.set_info("无法打开提词器".into());
        return;
    }
    let weak = d.as_weak();
    let parent = panel.as_weak();
    slint::Timer::single_shot(Duration::from_millis(30), move || {
        let (Some(d), Some(panel)) = (weak.upgrade(), parent.upgrade()) else {
            return;
        };
        if !d.window().is_visible() {
            return;
        }
        unsafe {
            let Some(h) = desktop::panel_handle(&d).filter(|&h| {
                let style = GetWindowLongPtrW(h, GWL_EXSTYLE);
                SetWindowLongPtrW(
                    h,
                    GWL_EXSTYLE,
                    (style | (WS_EX_LAYERED | WS_EX_TOOLWINDOW) as isize)
                        & !(WS_EX_APPWINDOW as isize),
                );
                SetLayeredWindowAttributes(h, 0, 212, LWA_ALPHA) != 0
                    && SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) != 0
                    && excluded(h)
            }) else {
                let _ = d.hide();
                panel.set_info("无法确认捕获排除，已阻止显示提词器".into());
                return;
            };
            let mut work = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(
                MonitorFromWindow(
                    desktop::panel_handle(&panel).unwrap_or(h),
                    MONITOR_DEFAULTTONEAREST,
                ),
                &mut work,
            );
            let r = work.rcWork;
            let point = windows_sys::Win32::Foundation::POINT { x: pos.x, y: pos.y };
            let dest = if first || MonitorFromPoint(point, MONITOR_DEFAULTTONULL).is_null() {
                PhysicalPosition::new(
                    r.left + ((r.right - r.left - d.window().size().width as i32) / 2).max(0),
                    r.top + 24,
                )
            } else {
                pos
            };
            d.set_protected_window(true);
            d.window().set_position(dest);
            SetForegroundWindow(h);
        }
    });
}

#[test]
#[ignore = "requires interactive Windows desktop and ffmpeg"]
fn capture_excludes_prompter() {
    use crate::{config::Store, engine};
    use slint::{
        LogicalPosition,
        platform::{PointerEventButton, WindowEvent},
    };
    use std::{ptr::null_mut, sync::mpsc, thread};
    use windows_sys::{
        Win32::{Foundation::POINT, System::LibraryLoader::GetModuleHandleW},
        w,
    };
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path().to_owned());
    let panel = Panel::new().unwrap();
    panel.show().unwrap();
    let d = setup().unwrap();
    assert_eq!(d.get_speed(), 15);
    let card = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("STATIC"),
            null_mut(),
            WS_POPUP | WS_VISIBLE | 6,
            60,
            60,
            620,
            400,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null_mut()),
            null_mut(),
        )
    };
    assert!(!card.is_null());
    let (tx, rx) = mpsc::channel();
    let (send, events) = mpsc::channel();
    let (clock, seconds) = mpsc::channel();
    let relay = thread::spawn(move || {
        let mut saved = Vec::new();
        for event in events {
            match event {
                engine::Event::Time(s) => clock.send(s).unwrap(),
                engine::Event::Saved(path) => saved.push(path),
                _ => {}
            }
        }
        saved
    });
    let (start, ready) = mpsc::channel();
    let worker = thread::spawn(move || {
        ready.recv().unwrap();
        let result = engine::run(
            None,
            Some(desktop::Area(110, 110, 480, 240)),
            engine::Options {
                encoder: 4,
                ..Default::default()
            },
            false,
            store,
            rx,
            send,
        );
        slint::invoke_from_event_loop(|| slint::quit_event_loop().unwrap()).unwrap();
        result
    });
    let timer = slint::Timer::default();
    let mut tick = 0;
    let mut waiting = false;
    let mut paused = 0.;
    let ui = panel.clone_strong();
    let prompt = d.clone_strong();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            if waiting {
                for s in seconds.try_iter() {
                    assert_eq!(d.get_offset(), 0.);
                    println!("video {s}s, offset {}", d.get_offset());
                    if ready_to_scroll(s) {
                        assert_eq!(s, 5);
                        waiting = false;
                        d.set_running(true);
                        break;
                    }
                }
                return;
            }
            tick += 1;
            match tick {
                1 => toggle(&d, &ui),
                4 => {
                    assert!(d.get_protected_window(), "{}", ui.get_info());
                    d.window().set_position(PhysicalPosition::new(90, 90));
                    d.set_script("轻录屏提词器  测试文稿\n".repeat(20).into());
                }
                6 => {
                    let w = d.window();
                    let button = PointerEventButton::Left;
                    let position = LogicalPosition::new(80., 20.);
                    w.dispatch_event(WindowEvent::PointerPressed { position, button });
                    w.dispatch_event(WindowEvent::PointerMoved {
                        position: LogicalPosition::new(90., 30.),
                    });
                    w.dispatch_event(WindowEvent::PointerReleased { position, button });
                }
                8 => {
                    let pos = d.window().position();
                    assert!(pos.x > 90 && pos.y > 90);
                    let mut alpha = 0;
                    assert_ne!(
                        unsafe {
                            GetLayeredWindowAttributes(
                                desktop::panel_handle(&d).unwrap(),
                                null_mut(),
                                &mut alpha,
                                null_mut(),
                            )
                        },
                        0
                    );
                    assert_eq!(alpha, 212);
                    assert_eq!(
                        unsafe { WindowFromPoint(POINT { x: 200, y: 200 }) },
                        desktop::panel_handle(&d).unwrap()
                    );
                    assert_eq!(d.get_offset(), 0.);
                    waiting = true;
                    start.send(()).unwrap();
                }
                17 => {
                    paused = d.get_offset();
                    println!("scroll {paused}");
                    assert!(paused > 0.);
                    d.set_running(false);
                    tx.send(engine::Action::Photo).unwrap();
                }
                20 => {
                    assert_eq!(paused, d.get_offset());
                    d.set_running(true);
                    d.set_follow(false);
                }
                23 => {
                    assert_eq!(paused, d.get_offset());
                    d.set_follow(true);
                    d.set_speed(100);
                }
                29 => {
                    assert!(d.get_offset() > paused + 25.);
                    paused = d.get_offset();
                    d.invoke_dismiss();
                }
                31 => {
                    assert_eq!(paused, d.get_offset());
                    toggle(&d, &ui)
                }
                36 => {
                    assert!(d.get_protected_window() && !d.get_script().is_empty());
                    assert!(d.get_offset() > paused);
                    tx.send(engine::Action::Stop).unwrap();
                }
                _ => {}
            }
        },
    );
    slint::run_event_loop().unwrap();
    unsafe {
        DestroyWindow(card);
    }
    worker.join().unwrap().unwrap();
    assert_ne!(
        unsafe { SetWindowDisplayAffinity(desktop::panel_handle(&prompt).unwrap(), WDA_NONE) },
        0
    );
    verify(&prompt, &panel);
    assert!(!prompt.window().is_visible());
    let mut count = 0;
    for path in relay.join().unwrap() {
        count += 1;
        let out = engine::ffmpeg()
            .unwrap()
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
            .output()
            .unwrap();
        println!(
            "{:?}: {} frames, minimum {:?}",
            path.extension(),
            out.stdout.len() / (480 * 240 * 3),
            out.stdout.iter().min()
        );
        assert!(out.status.success() && out.stdout.len() >= 480 * 240 * 3);
        assert!(out.stdout.iter().all(|&c| c > 235));
    }
    assert_eq!(count, 2);
}
