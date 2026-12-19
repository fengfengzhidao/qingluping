use crate::Panel;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Model};
use std::{io, ptr::null};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const SYSTEM: usize = 1;
const MIC: usize = 2;
pub(crate) struct Menu(HMENU);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
impl Menu {
    pub(crate) fn append(&self, id: usize, text: &str, flags: u32) -> io::Result<()> {
        let title: Vec<u16> = text.replace('&', "&&").encode_utf16().chain([0]).collect();
        if unsafe { AppendMenuW(self.0, flags, id, title.as_ptr()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
fn cursor() -> io::Result<POINT> {
    let mut pos = POINT::default();
    if unsafe { GetCursorPos(&mut pos) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(pos)
}
fn apply(ui: &Panel, audio: bool, id: usize) {
    if id == SYSTEM {
        if audio {
            ui.set_sound_system(!ui.get_sound_system())
        } else {
            ui.set_system_audio(!ui.get_system_audio())
        }
    } else if (MIC..MIC + ui.get_microphones().row_count()).contains(&id) {
        let index = (id - MIC) as i32;
        if audio {
            ui.set_sound_mic(index)
        } else {
            ui.set_mic(index)
        }
    } else {
        return;
    }
    ui.set_info("".into());
}

impl Menu {
    pub(crate) fn empty() -> io::Result<Self> {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(menu))
    }
    pub(crate) fn popup(&self, ui: &Panel) -> io::Result<usize> {
        let pos = cursor()?;
        let handle = ui.window().window_handle();
        let RawWindowHandle::Win32(native) =
            handle.window_handle().map_err(io::Error::other)?.as_raw()
        else {
            return Err(io::Error::other("窗口不可用"));
        };
        let id = unsafe {
            TrackPopupMenu(
                self.0,
                TPM_RETURNCMD | TPM_NONOTIFY,
                pos.x,
                pos.y,
                0,
                native.hwnd.get() as _,
                null(),
            ) as usize
        };
        Ok(id)
    }
}

slint::slint! {
    #[edition = "1.19"]
    import { ScrollView, Slider, Palette } from "std-widgets.slint";
    component Volume inherits Rectangle {
        in property <bool> available;
        in property <float> level;
        in property <string> status;
        in-out property <float> volume <=> slider.value;
        Text { x:0px; y:0px; height:18px; text: available ? status : "未开启"; color:status=="设备不可用" || status=="音量过高" ? #c12c39 : #597592; font-size:12px; }
        Rectangle { x:74px; y:6px; width:parent.width - 74px; height:6px; background:#e8edf4; border-radius:3px;
            Rectangle { x:0px; width: available ? parent.width * level : 0px; background:level > 0.94 ? #db4141 : #0da67c; border-radius:3px; }
        }
        slider := Slider { x:0px; y:20px; height:26px; width:parent.width - 54px; minimum:0; maximum:150; step:1; enabled:available; }
        Text { x:parent.width - 50px; width:50px; y:20px; height:26px; horizontal-alignment:right; vertical-alignment:center; text:round(volume) + "%"; color:available ? #155aab : #8799ae; font-size:13px; }
    }
    export component SoundPicker inherits Window {
        title: "选择声音"; no-frame: true;
        default-font-family: "Microsoft YaHei UI";
        width: 308px; height: 291px + min(7, devices.length) * 36px;
        background: white;
        init => { Palette.color-scheme = ColorScheme.light; }
        in-out property <float> system-volume <=> sys.volume;
        in-out property <float> mic-volume <=> mic.volume;
        in-out property <bool> echo-cancel;
        in-out property <bool> noise-suppression;
        in-out property <bool> auto-gain;
        in property <float> system-level;
        in property <float> mic-level;
        in property <string> system-status;
        in property <string> mic-status;
        in property <[string]> devices;
        in property <bool> system;
        in property <int> selected;
        callback choose(int);
        callback dismiss();
        forward-focus: keys;
        keys := FocusScope {
            key-pressed(e) => {
                if e.text == Key.Escape { root.dismiss(); return accept; }
                if e.text == " " { root.choose(1); return accept; }
                if e.text == Key.DownArrow || e.text == Key.UpArrow {
                    root.choose(2 + mod(root.selected + root.devices.length + (e.text == Key.DownArrow ? 1 : -1), root.devices.length));
                    return accept;
                }
                return reject;
            }
        }
        Rectangle {
            border-width: 1px; border-color: #cbd9ea;
            Rectangle {
                x: 8px; y: 7px; width: parent.width - 16px; height: 38px;
                background: toggle.has-hover ? #f3f7fc : transparent; border-radius: 6px;
                Text { x: 10px; text: "录制系统音频"; font-size: 14px; font-weight: 600; color: #1c344f; vertical-alignment: center; }
                Rectangle {
                    x: parent.width - 46px; y: 9px; width: 36px; height: 20px; border-radius: 10px;
                    background: root.system ? #176ad6 : #a7b5c6;
                    Rectangle { x: root.system ? 19px : 3px; y: 3px; width: 14px; height: 14px; border-radius: 7px; background: white; }
                }
                toggle := TouchArea { mouse-cursor: pointer; clicked => { root.choose(1); } }
            }
            sys := Volume { x:18px; y:46px; width:parent.width - 36px; height:46px; available:root.system; level:root.system-level; status:root.system-status; }
            Rectangle { x: 17px; y: 98px; width: parent.width - 34px; height: 1px; background: #e6edf5; }
            Text { x: 18px; y: 106px; text: "麦克风"; font-size: 14px; font-weight:600; color: #1c344f; }
            mic := Volume { x:18px; y:130px; width:parent.width - 36px; height:46px; available:root.selected>0; level:root.mic-level; status:root.mic-status; }
            view := ScrollView {
                x: 8px; y: 182px; width: parent.width - 16px; height: parent.height - 291px;
                content-width: self.visible-width;
                VerticalLayout {
                    width: view.visible-width;
                    for name[i] in root.devices: Rectangle {
                        height: 36px;
                        property <int> idx: mod(i+1, root.devices.length);
                        property <bool> chosen: root.selected == idx;
                        border-radius: 6px;
                        background: chosen ? #e8f2ff : hit.has-hover ? #f2f6fb : transparent;
                        Text { x: 10px; width: parent.width - 41px; text: root.devices[parent.idx]; overflow: elide; color: parent.chosen ? #1560bd : #243b56; font-size: 13px; vertical-alignment: center; }
                        if chosen: Text { x: parent.width - 28px; text: "\u{e73e}"; font-family: "Segoe MDL2 Assets"; font-size: 15px; color: #176ad6; vertical-alignment: center; }
                        hit := TouchArea { mouse-cursor: pointer; clicked => {root.choose(parent.idx + 2);} }
                    }
                }
            }
            Rectangle { x:17px; y:parent.height - 104px; width:parent.width - 34px; height:1px; background:#e6edf5; }
            for label[i] in ["回声消除","麦克风降噪","自动增益"]: Rectangle {
                x:8px; y:parent.height - 100px + i * 31px; width:parent.width - 16px; height:31px;
                property <bool> checked:i==0 ? root.echo-cancel : i==1 ? root.noise-suppression : root.auto-gain;
                background: switch-hit.has-hover ? #f3f7fc : transparent; border-radius:6px;
                Text { x:10px; text:label; color:#243b56; font-size:13px; vertical-alignment:center; }
                if i==0: Text { x:78px; text:"需同时录制系统声音"; color:#647991; font-size:11px; vertical-alignment:center; }
                Rectangle { x:parent.width - 46px; y:6px; width:36px; height:20px; border-radius:10px; property <bool> on:parent.checked; background:self.on ? #176ad6 : #a7b5c6;
                    Rectangle { x:parent.on ? 19px : 3px; y:3px; width:14px; height:14px; border-radius:7px; background:white; }
                }
                switch-hit := TouchArea { mouse-cursor:pointer; clicked => {
                    if i==0 {root.echo-cancel=!root.echo-cancel;} else if i==1 {root.noise-suppression=!root.noise-suppression;} else {root.auto-gain=!root.auto-gain;}
                } }
            }
        }
    }
}
#[derive(Default)]
pub struct Preview {
    opened: bool,
    system: Option<crate::audio::Meter>,
    mic: Option<crate::audio::Meter>,
    selected: i32,
}
impl Preview {
    pub fn poll(
        &mut self,
        d: &SoundPicker,
        ui: &Panel,
        inputs: &crate::Inputs,
        store: &crate::config::Store,
    ) {
        if !d.window().is_visible() {
            if self.opened {
                *self = Self::default();
                let mut cfg = store.get();
                let volumes = [d.get_system_volume(), d.get_mic_volume()].map(|v| v.round() as u16);
                if cfg.volumes != volumes
                    || cfg.echo_cancel != d.get_echo_cancel()
                    || cfg.noise_suppression != d.get_noise_suppression()
                    || cfg.auto_gain != d.get_auto_gain()
                {
                    cfg.echo_cancel = d.get_echo_cancel();
                    cfg.noise_suppression = d.get_noise_suppression();
                    cfg.auto_gain = d.get_auto_gain();
                    cfg.volumes = volumes;
                    if let Err(e) = store.save(cfg) {
                        ui.set_info(format!("声音设置保存失败 ({e})").into());
                    }
                }
            }
            return;
        }
        if !self.opened {
            self.opened = true;
            let cfg = store.get();
            d.set_echo_cancel(cfg.echo_cancel);
            d.set_noise_suppression(cfg.noise_suppression);
            d.set_auto_gain(cfg.auto_gain);
            let [sys, mic] = cfg.volumes;
            d.set_system_volume(sys.min(150) as f32);
            d.set_mic_volume(mic.min(150) as f32);
        }
        if d.get_system() != self.system.is_some() {
            self.system = d
                .get_system()
                .then(|| crate::audio::Meter::start(true, None));
        }
        let index = d.get_selected();
        if self.selected != index {
            self.selected = index;
            self.mic = match index {
                1 => Some(crate::audio::Meter::start(false, None)),
                n if n >= 2 => inputs
                    .get((n - 2) as usize)
                    .map(|(_, device)| crate::audio::Meter::start(false, Some(device.clone()))),
                _ => None,
            };
        }
        let (level, status) = self
            .system
            .as_ref()
            .map(|m| m.read(d.get_system_volume().round() as u16))
            .unwrap_or_default();
        d.set_system_level(level);
        d.set_system_status(status.into());
        let (level, status) = self
            .mic
            .as_ref()
            .map(|m| m.read(d.get_mic_volume().round() as u16))
            .unwrap_or_default();
        d.set_mic_level(level);
        d.set_mic_status(status.into());
    }
}
fn sync(d: &SoundPicker, ui: &Panel, audio: bool) {
    d.set_system(if audio {
        ui.get_sound_system()
    } else {
        ui.get_system_audio()
    });
    d.set_selected(if audio {
        ui.get_sound_mic()
    } else {
        ui.get_mic()
    });
}
fn handle(window: &slint::Window) -> io::Result<HWND> {
    let h = window.window_handle();
    let RawWindowHandle::Win32(native) = h.window_handle().map_err(io::Error::other)?.as_raw()
    else {
        return Err(io::Error::other("窗口不可用"));
    };
    Ok(native.hwnd.get() as HWND)
}
pub fn show(d: &SoundPicker, ui: &Panel) -> io::Result<()> {
    let audio = ui.get_audio_only();
    d.set_devices(ui.get_microphones());
    sync(d, ui, audio);
    let weak = d.as_weak();
    let parent = ui.as_weak();
    d.on_choose(move |id| {
        if let (Some(d), Some(ui)) = (weak.upgrade(), parent.upgrade()) {
            apply(&ui, audio, id as usize);
            sync(&d, &ui, audio);
        }
    });
    let weak = d.as_weak();
    d.on_dismiss(move || {
        if let Some(d) = weak.upgrade() {
            let _ = d.hide();
        }
    });
    let owner = handle(ui.window())?;
    let pos = cursor()?;
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(
            MonitorFromPoint(pos, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let work = monitor.rcWork;
    let scale = ui.window().scale_factor();
    let width = (308. * scale).ceil() as i32;
    let height = ((291 + 36 * d.get_devices().row_count().min(7)) as f32 * scale).ceil() as i32;
    let x = (pos.x - width + 42).min(work.right - width).max(work.left);
    let y = if pos.y + height + 8 <= work.bottom {
        pos.y + 8
    } else {
        (pos.y - height - 8).max(work.top)
    };
    d.window().set_position(slint::PhysicalPosition::new(x, y));
    d.show().map_err(io::Error::other)?;
    // Winit creates the native window after this event handler returns.
    let weak = d.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(20), move || {
        let Some(d) = weak.upgrade() else { return };
        if !d.window().is_visible() {
            return;
        }
        let Ok(hwnd) = handle(d.window()) else { return };

        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner as isize);
            SetWindowLongPtrW(
                hwnd,
                GWL_EXSTYLE,
                (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) | WS_EX_TOOLWINDOW as isize)
                    & !(WS_EX_APPWINDOW as isize),
            );
            if GetForegroundWindow() == owner {
                SetForegroundWindow(hwnd);
            }
        }
    });
    Ok(())
}
pub fn close_if_inactive(d: &SoundPicker) {
    if d.window().is_visible()
        && handle(d.window()).is_ok_and(|h| h != unsafe { GetForegroundWindow() })
    {
        let _ = d.hide();
    }
}
#[cfg(test)]
pub fn test_sequence(d: &SoundPicker) {
    let hwnd = handle(d.window()).unwrap();
    let system = d.get_system();
    for id in [SYSTEM, MIC + 1, MIC, SYSTEM] {
        d.invoke_choose(id as i32);
        assert_eq!(handle(d.window()).unwrap(), hwnd);
        assert!(d.window().is_visible());
        if id >= MIC {
            assert_eq!(d.get_selected(), (id - MIC) as i32);
        }
    }
    assert_eq!(d.get_system(), system);
    if let Ok(image) = d.window().take_snapshot() {
        let header = format!("P6\n{} {}\n255\n", image.width(), image.height());
        let mut data = header.into_bytes();
        for px in image.as_slice() {
            data.extend([px.r, px.g, px.b]);
        }
        std::fs::write("target/sound.ppm", data).unwrap();
    }
    d.window()
        .dispatch_event(slint::platform::WindowEvent::KeyPressed {
            text: slint::platform::Key::Escape.into(),
        });
    assert!(!d.window().is_visible());
}
