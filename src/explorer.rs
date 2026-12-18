use std::{
    ffi::OsString,
    io,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    process::Command,
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Shell::{Folder2, IShellFolderViewDual, IShellWindows, IWebBrowserApp, ShellWindows},
    },
    core::{Interface, Result},
};
use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

fn folder_window(shell: &IShellWindows, index: i32) -> Result<(HWND, PathBuf)> {
    unsafe {
        let browser: IWebBrowserApp = shell.Item(&index.into())?.cast()?;
        let view: IShellFolderViewDual = browser.Document()?.cast()?;
        let folder: Folder2 = view.Folder()?.cast()?;
        let path = folder.Self_()?.Path()?;
        Ok((browser.HWND()?.0 as HWND, OsString::from_wide(&path).into()))
    }
}

fn find_window(dir: &Path) -> Option<HWND> {
    let target = dir.canonicalize().ok()?;
    let shell: IShellWindows =
        unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER) }.ok()?;
    for i in 0..unsafe { shell.Count() }.ok()? {
        // A window can close during enumeration. Skip virtual folders and stale entries.
        if let Ok((hwnd, path)) = folder_window(&shell, i)
            && path.is_absolute()
            && path.canonicalize().is_ok_and(|p| p == target)
            && unsafe { IsWindow(hwnd) != 0 }
        {
            return Some(hwnd);
        }
    }
    None
}

// Run on a dedicated thread so a slow Explorer COM call cannot block recording controls.
pub fn open(dir: PathBuf) -> io::Result<()> {
    unsafe {
        if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() {
            let window = find_window(&dir);
            CoUninitialize();
            if let Some(hwnd) = window {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
                return Ok(());
            }
        }
    }
    Command::new("explorer.exe").arg(dir).spawn().map(|_| ())
}
