use crate::desktop::{Area, Region, bounds};
use std::{cell::Cell, io, ptr::null_mut, rc::Rc};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmFlush, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    w,
};

const B: i32 = 4;
#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Edit,
    Record,
    Pause,
}
#[derive(Clone, Copy)]
struct Drag {
    origin: Area,
    point: POINT,
    dx: i32,
    dy: i32,
}
struct State {
    area: Rc<Cell<Option<Region>>>,
    mode: Cell<Mode>,
    drag: Cell<Option<Drag>>,
}
pub struct Outline {
    hwnd: HWND,
    state: Box<State>,
    last: Cell<Option<(Region, Mode, i32, i32)>>,
    excluded: bool,
}
impl Drop for Outline {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}
impl Outline {
    pub fn new(area: Rc<Cell<Option<Region>>>) -> io::Result<Self> {
        let state = Box::new(State {
            area,
            mode: Cell::new(Mode::Edit),
            drag: Cell::new(None),
        });
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: GetModuleHandleW(null_mut()),
                lpszClassName: w!("QLP.Outline"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                class.lpszClassName,
                w!("选区边框"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                class.hInstance,
                null_mut(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*state as *const State) as isize);
            let excluded = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0;
            Ok(Self {
                hwnd,
                state,
                last: Cell::new(None),
                excluded,
            })
        }
    }
    #[cfg(test)]
    pub fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd) != 0 }
    }
    pub fn show(&self, mode: Option<Mode>) {
        let next = self.state.area.get().zip(mode).and_then(|(region, m)| {
            let screen = bounds(region.monitor)?;
            let Area(x, y, w, h) = region.area;
            (x + w <= (screen.right - screen.left) as u32
                && y + h <= (screen.bottom - screen.top) as u32)
                .then_some((region, m, screen.left, screen.top))
        });
        if self.last.replace(next) == next {
            return;
        }
        unsafe {
            if let Some((region, m, left, top)) = next
                && (m == Mode::Edit || self.excluded)
            {
                self.state.mode.set(m);
                if m != Mode::Edit {
                    self.state.drag.set(None);
                    if GetCapture() == self.hwnd {
                        ReleaseCapture();
                    }
                }
                layout(self.hwnd, region.area, m, left, top);
            } else {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }
    pub fn prepare(&self, selected: bool) {
        self.show(selected.then_some(Mode::Record));
        // Complete composition before WGC is allowed to acquire its first frame.
        unsafe {
            DwmFlush();
        }
    }
}

fn handles(w: i32, h: i32) -> impl Iterator<Item = (i32, i32, i32, i32)> {
    [-1, 0, 1].into_iter().flat_map(move |dx| {
        [-1, 0, 1]
            .into_iter()
            .map(move |dy| (dx, dy, B + (dx + 1) * w / 2, B + (dy + 1) * h / 2))
    })
}
fn layout(hwnd: HWND, Area(x, y, w, h): Area, mode: Mode, left: i32, top: i32) {
    let (w, h) = (w as i32, h as i32);
    unsafe {
        // The captured rectangle is a physical hole in the window, even without WDA.
        let ring = CreateRectRgn(0, 0, w + 2 * B, h + 2 * B);
        let cut = CreateRectRgn(B, B, w + B, h + B);
        CombineRgn(ring, ring, cut, RGN_DIFF);
        DeleteObject(cut);
        if mode == Mode::Edit {
            for (dx, dy, x, y) in handles(w, h) {
                let r = if dx == 0 && dy == 0 { 11 } else { 6 };
                let grip = CreateRectRgn(x - r, y - r, x + r, y + r);
                CombineRgn(ring, ring, grip, RGN_OR);
                DeleteObject(grip);
            }
        }
        if SetWindowRgn(hwnd, ring, 0) == 0 {
            DeleteObject(ring);
            ShowWindow(hwnd, SW_HIDE);
            return;
        }
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            left + x as i32 - B,
            top + y as i32 - B,
            w + 2 * B,
            h + 2 * B,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        InvalidateRect(hwnd, null_mut(), 0);
        UpdateWindow(hwnd);
    }
}
fn moved(d: Drag, p: POINT, maxw: i32, maxh: i32) -> Area {
    let Area(x, y, w, h) = d.origin;
    let axis = |start: u32, len: u32, delta: i32, edge: i32, max: i32| {
        let a = start as i32;
        let b = a + len as i32;
        let (lo, hi) = match edge {
            -1 => ((a + delta).clamp(0, (b - 8).max(0)), b),
            1 => (a, (b + delta).clamp(a + 8, max.max(a + 8))),
            _ => {
                let lo = if d.dx == 0 && d.dy == 0 {
                    (a + delta).clamp(0, (max - len as i32).max(0))
                } else {
                    a
                };
                (lo, lo + len as i32)
            }
        };
        (lo as u32, (hi - lo) as u32)
    };
    let (x, w) = axis(x, w, p.x - d.point.x, d.dx, maxw);
    let (y, h) = axis(y, h, p.y - d.point.y, d.dy, maxh);
    Area(x, y, w, h)
}

// State is heap allocated and lives on the UI thread until the HWND is detached.
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        let Some(state) = ptr.as_ref() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        let Some(region) = state.area.get() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        let area @ Area(x, y, w, h) = region.area;
        let mode = state.mode.get();
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let color = match mode {
                    Mode::Edit => 0x59da55,
                    Mode::Record => 0x4840f2,
                    Mode::Pause => 0x16b5ff,
                };
                let brush = CreateSolidBrush(color);
                FillRect(dc, &ps.rcPaint, brush);
                DeleteObject(brush);
                if mode == Mode::Edit {
                    let dark = CreateSolidBrush(0x26512c);
                    for (dx, dy, cx, cy) in handles(w as i32, h as i32) {
                        let center = dx == 0 && dy == 0;
                        let r = if center { 11 } else { 6 };
                        let rect = RECT {
                            left: cx - r,
                            top: cy - r,
                            right: cx + r,
                            bottom: cy + r,
                        };
                        FrameRect(dc, &rect, dark);
                        if center {
                            FillRect(
                                dc,
                                &RECT {
                                    left: cx - 7,
                                    top: cy - 1,
                                    right: cx + 7,
                                    bottom: cy + 1,
                                },
                                dark,
                            );
                            FillRect(
                                dc,
                                &RECT {
                                    left: cx - 1,
                                    top: cy - 7,
                                    right: cx + 1,
                                    bottom: cy + 7,
                                },
                                dark,
                            );
                        }
                    }
                    DeleteObject(dark);
                }
                EndPaint(hwnd, &ps);
                0
            }
            WM_NCHITTEST if mode != Mode::Edit => HTTRANSPARENT as isize,
            WM_CAPTURECHANGED => {
                state.drag.set(None);
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_SETCURSOR | WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP if mode == Mode::Edit => {
                let Some(screen) = bounds(region.monitor) else {
                    return 0;
                };
                let mut point = POINT::default();
                GetCursorPos(&mut point);
                point.x -= screen.left;
                point.y -= screen.top;
                let edge = |pos: i32, start: u32, size: u32| {
                    if (pos - start as i32).abs() <= 6 {
                        -1
                    } else if (pos - (start + size) as i32).abs() <= 6 {
                        1
                    } else {
                        0
                    }
                };
                let (dx, dy) = (edge(point.x, x, w), edge(point.y, y, h));
                if msg == WM_SETCURSOR {
                    let cursor = match (dx, dy) {
                        (0, 0) => IDC_SIZEALL,
                        (0, _) => IDC_SIZENS,
                        (_, 0) => IDC_SIZEWE,
                        (a, b) if a == b => IDC_SIZENWSE,
                        _ => IDC_SIZENESW,
                    };
                    SetCursor(LoadCursorW(null_mut(), cursor));
                    return 1;
                }
                if msg == WM_LBUTTONDOWN {
                    state.drag.set(Some(Drag {
                        origin: area,
                        point,
                        dx,
                        dy,
                    }));
                    SetCapture(hwnd);
                } else if let Some(d) = state.drag.get() {
                    let a = moved(
                        d,
                        point,
                        screen.right - screen.left,
                        screen.bottom - screen.top,
                    );
                    if a != area {
                        state.area.set(Some(Region { area: a, ..region }));
                        layout(hwnd, a, mode, screen.left, screen.top);
                    }
                    if msg == WM_LBUTTONUP {
                        state.drag.set(None);
                        ReleaseCapture();
                    }
                }
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
#[test]
fn drag_bounds() {
    let d = Drag {
        origin: Area(20, 30, 100, 90),
        point: POINT::default(),
        dx: 0,
        dy: 0,
    };
    let p = POINT { x: 500, y: -50 };
    assert_eq!(moved(d, p, 400, 300), Area(300, 0, 100, 90));
    assert_eq!(
        moved(Drag { dx: -1, dy: 1, ..d }, p, 400, 300),
        Area(112, 30, 8, 40)
    );
}

#[test]
#[ignore = "requires interactive WGC desktop"]
fn capture_excludes_outline() {
    use crate::{config::Store, engine};
    use std::{sync::mpsc, thread, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let store = Store::test(dir.path().to_owned());
    unsafe {
        // A temporary black test card covers the entire crop and all four edges.
        let card = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            null_mut(),
            WS_POPUP | WS_VISIBLE | 4,
            80,
            80,
            400,
            300,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null_mut()),
            null_mut(),
        );
        assert!(!card.is_null());
        UpdateWindow(card);
        let region = Region {
            monitor: windows_capture::monitor::Monitor::primary().unwrap(),
            area: Area(130, 130, 280, 180),
        };
        let frame = Outline::new(Rc::new(Cell::new(Some(region)))).unwrap();
        frame.show(Some(Mode::Edit));
        assert!(IsWindowVisible(frame.hwnd) != 0);
        assert_eq!(WindowFromPoint(POINT { x: 270, y: 220 }), frame.hwnd);
        frame.prepare(true);
        assert_ne!(WindowFromPoint(POINT { x: 270, y: 220 }), frame.hwnd);
        println!("WDA enabled: {}", frame.excluded);
        assert!(frame.excluded);
        let (tx, rx) = mpsc::channel();
        let (send, events) = mpsc::channel();
        let worker = thread::spawn(move || {
            engine::run(
                None,
                Some(Area(110, 110, 320, 220)),
                engine::Options::default(),
                false,
                store,
                rx,
                send,
            )
        });
        for tick in 0..90 {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            if tick == 38 {
                tx.send(engine::Action::Photo).unwrap();
            }
            if tick == 55 {
                frame.show(Some(Mode::Pause));
            }
            thread::sleep(Duration::from_millis(20));
        }
        let _ = tx.send(engine::Action::Stop);
        worker.join().unwrap().unwrap();
        drop(frame);
        DestroyWindow(card);
        let mut count = 0;
        for event in events.try_iter() {
            if let engine::Event::Saved(path) = event {
                let out = engine::ffmpeg()
                    .unwrap()
                    .args(["-v", "error", "-i"])
                    .arg(&path)
                    .args(["-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"])
                    .output()
                    .unwrap();
                assert!(out.status.success() && out.stdout.len() >= 320 * 220 * 3);
                for pixel in out.stdout.chunks_exact(3) {
                    assert!(
                        pixel[0].abs_diff(pixel[1]) < 60 && pixel[1].abs_diff(pixel[2]) < 60,
                        "unexpected border pixel: {pixel:?}"
                    );
                }
                println!(
                    "{} frames checked: {:?}",
                    out.stdout.len() / (320 * 220 * 3),
                    path.extension()
                );
                count += 1;
            }
        }
        assert_eq!(count, 2);
    }
}
