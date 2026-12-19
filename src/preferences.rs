use crate::{
    Panel, Preferences,
    config::{Config, Store},
    keys::Keys,
};
use slint::ComponentHandle;
use std::{path::PathBuf, rc::Rc};

fn shortcut(text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<String> {
    let key = text.chars().next()?;
    let name = match key {
        '\u{f704}'..='\u{f71b}' => format!("F{}", key as u32 - 0xf704 + 1),
        c if c.is_ascii_alphanumeric() && (ctrl || alt || shift) => {
            c.to_ascii_uppercase().to_string()
        }
        '\u{01}'..='\u{1a}' if ctrl => ((key as u8 + 64) as char).to_string(),
        _ => return None,
    };
    let mut result = String::new();
    if ctrl {
        result.push_str("Ctrl+")
    }
    if alt {
        result.push_str("Alt+")
    }
    if shift {
        result.push_str("Shift+")
    }
    result.push_str(&name);
    Some(result)
}
fn restore(keys: &Keys, store: &Store, ui: &Panel) {
    if let Err(e) = keys.set(store.get().keys) {
        ui.set_info(format!("快捷键未启用，{e}").into());
    }
}
fn fill(d: &Preferences, c: &Config) {
    d.set_start(c.keys[0].as_str().into());
    d.set_pause(c.keys[1].as_str().into());
    d.set_photo(c.keys[2].as_str().into());
    d.set_directory(c.dir.to_string_lossy().as_ref().into());
    d.set_number(c.next.to_string().into());
    d.set_encoder(c.encoder);
    d.set_quality(c.quality);
    d.set_fps(c.fps);
    d.set_resolution(c.resolution);
    d.set_delay(c.delay);
    d.set_clicks(c.clicks);
    d.set_combos(c.combos);
    d.set_key_style(c.key_style);
    d.set_key_size(c.key_size);
    d.set_key_duration(c.key_duration);
    d.set_key_rows(c.key_rows);
    d.set_camera(c.camera);
    d.set_cam_size(c.cam_size);
    d.set_to_tray(c.to_tray);
    d.set_auto_hide(c.auto_hide);
    d.set_naming(c.naming.as_str().into());
    d.set_updates(c.updates);
    d.set_format(c.format);
    d.set_rate(c.rate);
    d.set_bitrate(c.bitrate);
    d.set_notice("".into());
}
pub fn display(ui: &Panel, c: &Config) {
    ui.set_encoder(c.encoder);
}
pub fn show(ui: &Panel, d: &Preferences, c: &Config) {
    fill(d, c);
    ui.set_editing(true);
    if d.show().is_err() {
        ui.set_editing(false);
    }
}
fn apply(d: &Preferences, ui: &Panel, store: &Store, keys: &Keys) -> Result<(), String> {
    let dir = PathBuf::from(d.get_directory().trim().trim_matches('"'));
    if !dir.is_absolute() {
        return Err("请填写完整的保存路径，或点击浏览选择文件夹".into());
    }
    let next = d
        .get_number()
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|n| (1..=9999999999).contains(n))
        .ok_or("编号范围为 1 至 9999999999")?;
    let naming = d.get_naming().trim().to_owned();
    crate::config::filename(&naming, "录制", next)?;
    let previous = store.get();
    let config = Config {
        auto_hide: d.get_auto_hide(),
        naming,
        volumes: previous.volumes,
        echo_cancel: previous.echo_cancel,
        noise_suppression: previous.noise_suppression,
        auto_gain: previous.auto_gain,
        keys: [d.get_start(), d.get_pause(), d.get_photo()].map(|k| k.trim().to_owned()),
        dir,
        next,
        encoder: d.get_encoder(),
        quality: d.get_quality(),
        fps: d.get_fps(),
        resolution: d.get_resolution(),
        delay: d.get_delay(),
        clicks: d.get_clicks(),
        combos: d.get_combos(),
        key_style: d.get_key_style(),
        key_size: d.get_key_size(),
        key_duration: d.get_key_duration(),
        key_rows: d.get_key_rows(),
        camera: d.get_camera(),
        cam_size: d.get_cam_size(),
        to_tray: d.get_to_tray(),
        updates: d.get_updates(),
        format: d.get_format(),
        rate: d.get_rate(),
        bitrate: d.get_bitrate(),
    };
    std::fs::create_dir_all(&config.dir)
        .and_then(|_| tempfile::NamedTempFile::new_in(&config.dir))
        .map_err(|e| format!("保存目录不可写 ({e})"))?;
    keys.set(config.keys.clone())?;
    if let Err(e) = store.save(config.clone()) {
        let _ = keys.set(store.get().keys);
        return Err(format!("保存设置失败 ({e})"));
    }
    display(ui, &config);
    ui.set_info("".into());
    Ok(())
}
pub fn setup(
    ui: &Panel,
    store: Store,
    keys: Rc<Keys>,
) -> Result<Preferences, slint::PlatformError> {
    let d = Preferences::new()?;
    d.on_example(|name, number| {
        crate::config::filename(&name, "录制", number.parse().unwrap_or(1))
            .map(|n| format!("示例  {n}.mp4").into())
            .unwrap_or_else(|e| e.into())
    });
    d.on_key_preview(crate::shortcut_overlay::preview);
    d.set_version(concat!("v", env!("CARGO_PKG_VERSION")).into());
    if store.get().updates && !cfg!(test) {
        crate::updates::check(ui, &d);
    }
    let weak = d.as_weak();
    d.on_capture(move |text, ctrl, alt, shift| {
        let dialog = weak.unwrap();
        if let Some(value) = shortcut(&text, ctrl, alt, shift) {
            dialog.set_notice("".into());
            value.into()
        } else {
            if text
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                dialog.set_notice("字母或数字请搭配 Ctrl、Alt 或 Shift".into());
            }
            "".into()
        }
    });
    let resume = keys.clone();
    let previous = store.clone();
    let parent = ui.as_weak();
    d.window().on_close_requested(move || {
        if let Some(ui) = parent.upgrade() {
            restore(&resume, &previous, &ui);
            ui.set_editing(false);
        }
        slint::CloseRequestResponse::HideWindow
    });
    let parent = ui.as_weak();
    let weak = d.as_weak();
    d.on_command(move |id| {
        let Some(ui) = parent.upgrade() else { return };
        let d = weak.unwrap();
        match id {
            6 => {
                if let Err(e) = apply(&d, &ui, &store, &keys) {
                    d.set_notice(e.into());
                    return;
                }
                let _ = d.hide();
                ui.set_editing(false);
                ui.invoke_action(13);
                return;
            }
            4 => {
                crate::updates::check(&ui, &d);
                return;
            }
            5 => {
                crate::updates::open();
                return;
            }
            2 => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_directory(d.get_directory().as_str())
                    .pick_folder()
                {
                    d.set_directory(path.to_string_lossy().as_ref().into());
                }
                return;
            }
            3 => {
                fill(&d, &Config::default());
                return;
            }
            1 => {
                if let Err(e) = apply(&d, &ui, &store, &keys) {
                    d.set_notice(e.into());
                    return;
                }
            }
            _ => restore(&keys, &store, &ui),
        }
        let _ = d.hide();
        ui.set_editing(false);
    });
    Ok(d)
}

#[test]
fn key_capture() {
    assert_eq!(
        shortcut("f", true, false, true).as_deref(),
        Some("Ctrl+Shift+F")
    );
    assert_eq!(
        shortcut("\u{f705}", false, false, false).as_deref(),
        Some("F2")
    );
    assert_eq!(
        shortcut("7", true, true, false).as_deref(),
        Some("Ctrl+Alt+7")
    );
    assert_eq!(shortcut("x", false, false, false), None);
}
