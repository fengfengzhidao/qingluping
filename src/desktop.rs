use std::{io, ptr::null_mut};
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
impl Area {
    fn between(a: POINT, b: POINT) -> Option<Self> {
        let w = a.x.abs_diff(b.x);
        let h = a.y.abs_diff(b.y);
        (w >= 8 && h >= 8).then_some(Self(a.x.min(b.x) as u32, a.y.min(b.y) as u32, w, h))
    }
}
#[derive(Default)]
struct Selection {
    start: Option<POINT>,
    area: Option<Area>,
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
            WM_CLOSE | WM_KILLFOCUS => {
                (*ptr).area = None;
                (*ptr).done = true;
            }
            WM_KEYDOWN if wp == VK_ESCAPE as usize => {
                (*ptr).area = None;
                (*ptr).done = true;
            }
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => {
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                let p = POINT {
                    x: (lp as i16 as i32).clamp(0, r.right),
                    y: ((lp >> 16) as i16 as i32).clamp(0, r.bottom),
                };
                if msg == WM_LBUTTONDOWN {
                    (*ptr).start = Some(p);
                    SetCapture(hwnd);
                }
                if let Some(a) = (*ptr).start {
                    (*ptr).area = Area::between(a, p);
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
                if let Some(Area(x, y, w, h)) = (*ptr).area {
                    let mut rect = RECT {
                        left: x as i32,
                        top: y as i32,
                        right: (x + w) as i32,
                        bottom: (y + h) as i32,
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
                TextOutW(dc, 32, 32, txt.as_ptr(), txt.len() as i32);
                EndPaint(hwnd, &ps);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}
pub fn select() -> io::Result<Option<Area>> {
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
        let mut state = Selection::default();
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TOOLWINDOW,
            class.lpszClassName,
            w!("框选录制区域"),
            WS_POPUP,
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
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
                PostMessageW(h, WM_LBUTTONDOWN, 1, 400 | (350 << 16));
                PostMessageW(h, WM_MOUSEMOVE, 1, 60 | (80 << 16));
                PostMessageW(h, WM_LBUTTONUP, 0, 60 | (80 << 16));
                return;
            }
        }
    });
    assert_eq!(select().unwrap(), Some(Area(60, 80, 340, 270)));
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

pub(crate) fn panel_handle(ui: &crate::Panel) -> Option<HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::ComponentHandle;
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
