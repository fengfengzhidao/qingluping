use crate::{Panel, Preferences};
use slint::ComponentHandle;
use std::{os::windows::process::CommandExt, process::Command};

const RELEASE: &str = "https://github.com/fengfengzhidao/qingluping/releases/latest";

fn version(s: &str) -> Option<[u32; 3]> {
    s.strip_prefix('v')
        .unwrap_or(s)
        .split('.')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .try_into()
        .ok()
}

fn latest() -> Option<String> {
    let curl = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join(r"System32\curl.exe");
    let out = Command::new(curl)
        .creation_flags(0x08000000)
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "10",
            "--max-filesize",
            "1048576",
            "-A",
            "QingLuPing",
            "https://api.github.com/repos/fengfengzhidao/qingluping/releases/latest",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let data: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let tag = data["tag_name"].as_str()?;
    version(tag)?;
    Some(tag.to_owned())
}

pub fn check(ui: &Panel, d: &Preferences) {
    if d.get_update_status().as_str() == "正在检查更新…" {
        return;
    }
    d.set_update_status("正在检查更新…".into());
    let parent = ui.as_weak();
    let dialog = d.as_weak();
    std::thread::spawn(move || {
        let tag = latest();
        let _ = dialog.upgrade_in_event_loop(move |d| {
            let newer = tag.as_deref().and_then(version) > version(env!("CARGO_PKG_VERSION"));
            d.set_has_update(newer);
            let msg = match tag {
                Some(v) if newer => format!("发现新版 {v}，点击「发布页面」下载"),
                Some(_) => "已是最新版本".to_owned(),
                None => "检查失败，请稍后重试或直接查看发布页面".to_owned(),
            };
            d.set_update_status(msg.into());
            if newer
                && let Some(ui) = parent.upgrade()
                && !ui.get_busy()
                && ui.get_info().is_empty()
            {
                ui.set_info("有新版本可用，请查看「设置 → 通用设置」".into());
            }
        });
    });
}
pub fn open() {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let url: Vec<_> = RELEASE.encode_utf16().chain([0]).collect();
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::w!("open"),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}
#[test]
fn stable_versions() {
    assert!(version("v1.10.0") > version("1.9.99"));
    assert_eq!(version("v1.2.3-beta"), None);
    assert_eq!(version("v1.2.3.4"), None);
}
