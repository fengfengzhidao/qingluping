use std::{io, ptr::null_mut};
use windows_capture::monitor::Monitor;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{LibraryLoader::GetModuleHandleW, Threading::*},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};
use windows_sys::w;

const PANEL_MARKER: *const u16 = w!("QingLuPing.Panel.D679E95F");
pub struct Instance(HANDLE);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Instance {
    pub fn acquire() -> io::Result<Option<Self>> {
        unsafe {
            let h = CreateEventW(null_mut(), 0, 0, w!("Local\\QingLuPing.Activate.D679E95F"));
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let guard = Self(h);
            if exists {
                // The newly launched process can grant foreground access to the original UI.
                let mut hwnd = null_mut();
                loop {
                    hwnd = FindWindowExW(null_mut(), hwnd, std::ptr::null(), w!("轻录屏"));
                    if hwnd.is_null() {
                        break;
                    }
                    if !GetPropW(hwnd, PANEL_MARKER).is_null() {
                        let mut pid = 0;
                        GetWindowThreadProcessId(hwnd, &mut pid);
                        AllowSetForegroundWindow(pid);
                        break;
                    }
                }
                if SetEvent(h) == 0 {
                    return Err(io::Error::last_os_error());
                }
                return Ok(None);
            }
            Ok(Some(guard))
        }
    }
    pub fn restore(&self, ui: &crate::Panel) {
        let Some(hwnd) = panel_handle(ui) else { return };
        unsafe {
            if GetPropW(hwnd, PANEL_MARKER).is_null() {
                SetPropW(hwnd, PANEL_MARKER, hwnd);
            }
            if WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 {
                restore_panel(ui);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area(pub u32, pub u32, pub u32, pub u32);
// WGC crops are monitor-local physical pixels. Only Win32 window placement
// and cursor positions use signed virtual-desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub monitor: Monitor,
    pub area: Area,
}
pub fn bounds(monitor: Monitor) -> Option<RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    (unsafe { GetMonitorInfoW(monitor.as_raw_hmonitor(), &mut info) } != 0)
        .then_some(info.rcMonitor)
}

#[derive(Clone, Copy)]
struct Screen {
    monitor: Monitor,
    rect: RECT,
}
impl Screen {
    fn between(self, a: POINT, b: POINT) -> Option<Region> {
        let r = self.rect;
        let x = b.x.clamp(r.left, r.right);
        let y = b.y.clamp(r.top, r.bottom);
        let w = a.x.abs_diff(x);
        let h = a.y.abs_diff(y);
        (w >= 8 && h >= 8).then_some(Region {
            monitor: self.monitor,
            area: Area(
                (a.x.min(x) - r.left) as u32,
                (a.y.min(y) - r.top) as u32,
                w,
                h,
            ),
        })
    }
}
#[derive(Default)]
struct Selection {
    screens: Vec<Screen>,
    start: Option<(Screen, POINT)>,
    area: Option<Region>,
    done: bool,
}

// The picker runs on a dedicated UI thread. Its state lives until DestroyWindow returns.
unsafe extern "system" fn picker(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Selection;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        match msg {
            WM_CLOSE | WM_KILLFOCUS | WM_DISPLAYCHANGE => {
                (*ptr).area = None;
                (*ptr).done = true;
            }
            WM_KEYDOWN if wp == VK_ESCAPE as usize => {
                (*ptr).area = None;
                (*ptr).done = true;
            }
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => {
                let mut p = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                ClientToScreen(hwnd, &mut p);
                if msg == WM_LBUTTONDOWN {
                    let Some(screen) = (*ptr).screens.iter().find(|s| PtInRect(&s.rect, p) != 0)
                    else {
                        return 0;
                    };
                    (*ptr).start = Some((*screen, p));
                    SetCapture(hwnd);
                }
                if let Some((screen, a)) = (*ptr).start {
                    (*ptr).area = screen.between(a, p);
                    InvalidateRect(hwnd, null_mut(), 0);
                    if msg == WM_LBUTTONUP {
                        (*ptr).done = true;
                        ReleaseCapture();
                    }
                }
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let brush = CreateSolidBrush(0x221807);
                FillRect(dc, &r, brush);
                DeleteObject(brush);
                let mut label = "拖动鼠标框选录制区域    ·    Esc 取消".to_string();
                if let Some(Region {
                    area: Area(x, y, w, h),
                    ..
                }) = (*ptr).area
                    && let Some((screen, _)) = (*ptr).start
                {
                    let mut origin = POINT {
                        x: screen.rect.left + x as i32,
                        y: screen.rect.top + y as i32,
                    };
                    ScreenToClient(hwnd, &mut origin);
                    let mut rect = RECT {
                        left: origin.x,
                        top: origin.y,
                        right: origin.x + w as i32,
                        bottom: origin.y + h as i32,
                    };
                    let key = CreateSolidBrush(0xff00ff);
                    FillRect(dc, &rect, key);
                    DeleteObject(key);
                    let green = CreateSolidBrush(0x70ff00);
                    for _ in 0..4 {
                        InflateRect(&mut rect, 1, 1);
                        FrameRect(dc, &rect, green);
                    }
                    DeleteObject(green);
                    label = format!("{w} × {h} px");
                }
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0xffffff);
                let txt: Vec<u16> = label.encode_utf16().collect();
                for screen in &(*ptr).screens {
                    let mut p = POINT {
                        x: screen.rect.left,
                        y: screen.rect.top,
                    };
                    ScreenToClient(hwnd, &mut p);
                    TextOutW(dc, p.x + 32, p.y + 32, txt.as_ptr(), txt.len() as i32);
                }
                EndPaint(hwnd, &ps);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}
pub fn select() -> io::Result<Option<Region>> {
    unsafe {
        let module = GetModuleHandleW(null_mut());
        let class = WNDCLASSW {
            lpfnWndProc: Some(picker),
            hInstance: module,
            hCursor: LoadCursorW(null_mut(), IDC_CROSS),
            lpszClassName: w!("QLP.AreaPicker"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let screens = Monitor::enumerate()
            .map_err(io::Error::other)?
            .into_iter()
            .filter_map(|monitor| {
                Some(Screen {
                    monitor,
                    rect: bounds(monitor)?,
                })
            })
            .collect::<Vec<_>>();
        if screens.is_empty() {
            return Err(io::Error::other("未找到可用显示器"));
        }
        let mut state = Selection {
            screens,
            ..Default::default()
        };
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("框选录制区域"),
            WS_POPUP,
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
            null_mut(),
            null_mut(),
            module,
            null_mut(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw mut state) as isize);
        SetLayeredWindowAttributes(hwnd, 0xff00ff, 145, LWA_ALPHA | LWA_COLORKEY);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        SetFocus(hwnd);
        let mut msg = MSG::default();
        loop {
            if state.done || GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                break;
            }
            DispatchMessageW(&msg);
        }
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        DestroyWindow(hwnd);
        Ok(state.area)
    }
}

#[test]
fn secondary_screen_crop() {
    let screen = Screen {
        monitor: Monitor::from_raw_hmonitor(std::ptr::dangling_mut()),
        rect: RECT {
            left: -1600,
            top: -200,
            right: 0,
            bottom: 700,
        },
    };
    let start = POINT { x: -300, y: 100 };
    let crop = screen.between(start, POINT { x: -1500, y: -150 }).unwrap();
    assert_eq!(crop.monitor, screen.monitor);
    assert_eq!(crop.area, Area(100, 50, 1200, 250));
    assert_eq!(
        screen
            .between(start, POINT { x: 200, y: 1000 })
            .unwrap()
            .area,
        Area(1300, 300, 300, 600)
    );
    assert!(screen.between(start, POINT { x: -305, y: 200 }).is_none());
}

#[test]
#[ignore = "requires an interactive Windows desktop"]
fn picker_drag() {
    use std::thread;
    let sender = thread::spawn(|| unsafe {
        for _ in 0..100 {
            thread::sleep(std::time::Duration::from_millis(20));
            let h = FindWindowW(w!("QLP.AreaPicker"), null_mut());
            let mut id = 0;
            GetWindowThreadProcessId(h, &mut id);
            if id == std::process::id() && IsWindowVisible(h) != 0 {
                let pos = |x, y| {
                    let mut p = POINT { x, y };
                    ScreenToClient(h, &mut p);
                    p.x as isize | ((p.y as isize) << 16)
                };
                PostMessageW(h, WM_LBUTTONDOWN, 1, pos(400, 350));
                PostMessageW(h, WM_MOUSEMOVE, 1, pos(60, 80));
                PostMessageW(h, WM_LBUTTONUP, 0, pos(60, 80));
                return;
            }
        }
    });
    assert_eq!(
        select().unwrap(),
        Some(Region {
            monitor: Monitor::primary().unwrap(),
            area: Area(60, 80, 340, 270)
        })
    );
    sender.join().unwrap();
}

/// Query window metadata only. Never open a capture session for background windows.
pub fn listed(win: &windows_capture::window::Window) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    let h = win.as_raw_hwnd();
    unsafe {
        if !win.is_valid() || IsHungAppWindow(h) != 0 {
            return false;
        }
        let mut rect = RECT::default();
        let overlay = WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
        if GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & overlay == overlay {
            return false;
        }
        if IsIconic(h) == 0
            && (GetClientRect(h, &mut rect) == 0 || rect.right < 1 || rect.bottom < 1)
        {
            return false;
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), 4) >= 0
            && cloaked != 0
        {
            return false;
        }
        let mut affinity = 0;
        GetWindowDisplayAffinity(h, &mut affinity) == 0 || affinity == WDA_NONE
    }
}

pub(crate) fn panel_handle(ui: &impl slint::ComponentHandle) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = ui.window().window_handle();
    if let Ok(native) = handle.window_handle()
        && let RawWindowHandle::Win32(win) = native.as_raw()
    {
        return Some(win.hwnd.get() as HWND);
    }
    None
}

/// Restore the same HWND even if the picker's teardown activated another application.
pub fn restore_panel(ui: &crate::Panel) {
    use slint::ComponentHandle;
    ui.window().set_minimized(false);
    if let Some(hwnd) = panel_handle(ui) {
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
        }
    }
}

pub fn minimized(win: &windows_capture::window::Window) -> bool {
    unsafe { IsIconic(win.as_raw_hwnd()) != 0 }
}

pub fn available(win: &windows_capture::window::Window) -> bool {
    listed(win) && !minimized(win)
}

// Only on an explicit selection or capture request, never during enumeration.
pub fn restore_target(win: &windows_capture::window::Window) -> bool {
    if !listed(win) {
        return false;
    }
    if minimized(win) {
        unsafe {
            ShowWindowAsync(win.as_raw_hwnd(), SW_RESTORE);
        }
        for _ in 0..25 {
            if !minimized(win) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    available(win)
}
