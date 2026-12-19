use crate::{Panel, desktop, sound_menu::Menu};
use slint::ComponentHandle;
use std::{cell::Cell, ptr::null_mut};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    w,
};

const CALLBACK: u32 = WM_APP + 321;
thread_local! {
    static REQUEST:Cell<u32>=const{Cell::new(0)};
    static RESTART:Cell<u32>=const{Cell::new(0)};
    static INSTALLED:Cell<bool>=const{Cell::new(false)};
}
unsafe extern "system" fn notify(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if msg == CALLBACK && wp == 1 {
        match lp as u32 {
            WM_LBUTTONUP => REQUEST.set(1),
            WM_RBUTTONUP => REQUEST.set(2),
            _ => {}
        }
        return 0;
    }
    if msg != 0 && msg == RESTART.get() {
        INSTALLED.set(false)
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

#[derive(Default)]
pub struct Tray {
    icon: Option<NOTIFYICONDATAW>,
    tip: String,
    retry: Option<std::time::Instant>,
}
impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(icon) = &self.icon {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, icon);
                RemoveWindowSubclass(icon.hWnd, Some(notify), 1);
            }
        }
        INSTALLED.set(false);
    }
}
pub fn hide(ui: &Panel) -> bool {
    if !INSTALLED.get() {
        return false;
    }
    let Some(hwnd) = desktop::panel_handle(ui) else {
        return false;
    };
    ui.window().set_minimized(true);
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
    }
    true
}
pub fn hidden(ui: &Panel) -> bool {
    desktop::panel_handle(ui).is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) == 0 })
}

impl Tray {
    pub fn poll(&mut self, ui: &Panel) -> usize {
        if self.icon.is_none() {
            let Some(hwnd) = desktop::panel_handle(ui) else {
                return 0;
            };
            unsafe {
                let hicon = LoadIconW(GetModuleHandleW(std::ptr::null()), 1usize as _);
                if SetWindowSubclass(hwnd, Some(notify), 1, 0) == 0 {
                    return 0;
                }
                RESTART.set(RegisterWindowMessageW(w!("TaskbarCreated")));
                self.icon = Some(NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: hwnd,
                    uID: 1,
                    uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                    uCallbackMessage: CALLBACK,
                    hIcon: if hicon.is_null() {
                        LoadIconW(null_mut(), IDI_APPLICATION)
                    } else {
                        hicon
                    },
                    ..Default::default()
                });
            }
        }
        let icon = self.icon.as_mut().unwrap();
        let tip = if ui.get_countdown() > 0 {
            format!("轻录屏 · {} 秒后开始", ui.get_countdown())
        } else if ui.get_recording() {
            format!(
                "轻录屏 · {} {}",
                if ui.get_paused() {
                    "已暂停"
                } else if ui.get_audio_only() {
                    "录音中"
                } else {
                    "录制中"
                },
                ui.get_elapsed()
            )
        } else if ui.get_busy() {
            "轻录屏 · 正在处理".into()
        } else {
            "轻录屏 · 右键查看操作".into()
        };
        if (!INSTALLED.get() || self.tip != tip)
            && self.retry.is_none_or(|t| t.elapsed().as_secs() >= 3)
        {
            self.tip = tip;
            icon.szTip.fill(0);
            for (dst, c) in icon.szTip.iter_mut().zip(self.tip.encode_utf16()) {
                *dst = c;
            }
            let ok = unsafe {
                Shell_NotifyIconW(if INSTALLED.get() { NIM_MODIFY } else { NIM_ADD }, icon)
            } != 0;
            INSTALLED.set(ok);
            self.retry = (!ok).then(std::time::Instant::now);
            if !ok && hidden(ui) {
                desktop::restore_panel(ui)
            }
        }
        match REQUEST.replace(0) {
            1 => 1,
            2 => {
                unsafe {
                    SetForegroundWindow(icon.hWnd);
                }
                menu(ui).unwrap_or(1)
            }
            _ => 0,
        }
    }
}

fn menu(ui: &Panel) -> std::io::Result<usize> {
    let m = Menu::empty()?;
    m.append(1, "显示主面板", MF_STRING)?;
    let disabled =
        ui.get_editing() || ui.get_busy() && !ui.get_recording() && ui.get_countdown() == 0;
    let flags = if disabled { MF_GRAYED } else { MF_STRING };
    m.append(
        2,
        if ui.get_countdown() > 0 {
            "取消倒计时"
        } else if ui.get_recording() {
            "停止并保存"
        } else if ui.get_audio_only() {
            "开始录音"
        } else {
            "开始录制"
        },
        flags,
    )?;
    if ui.get_recording() {
        m.append(3, if ui.get_paused() { "继续" } else { "暂停" }, flags)?;
    }
    if !ui.get_audio_only() && ui.get_countdown() == 0 {
        m.append(4, "截图", flags)?;
    }
    m.append(
        5,
        "打开保存目录",
        if ui.get_countdown() > 0 {
            MF_GRAYED
        } else {
            flags
        },
    )?;
    m.append(0, "", MF_SEPARATOR)?;
    m.append(
        6,
        if ui.get_recording() {
            "停止、保存并退出"
        } else {
            "退出轻录屏"
        },
        if ui.get_picking() || ui.get_editing() {
            MF_GRAYED
        } else {
            MF_STRING
        },
    )?;
    m.popup(ui)
}
