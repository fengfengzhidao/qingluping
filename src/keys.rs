use std::{ptr::null_mut, sync::mpsc, thread, time::Duration};
use windows_sys::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
type Combo = (u32, u32);
fn parse(text: &str) -> Result<Combo, String> {
    let upper = text.to_ascii_uppercase();
    let mut mods = 0;
    let mut key = 0;
    for s in upper.split('+').map(str::trim) {
        let m = match s {
            "CTRL" => MOD_CONTROL,
            "SHIFT" => MOD_SHIFT,
            "ALT" => MOD_ALT,
            _ => 0,
        };
        if m != 0 && mods & m == 0 {
            mods |= m;
            continue;
        }
        if key != 0 {
            return Err(format!("快捷键格式错误  {text}"));
        }
        key = if s.len() == 1 && s.as_bytes()[0].is_ascii_alphanumeric() {
            s.as_bytes()[0] as u32
        } else if let Some(n) = s
            .strip_prefix('F')
            .and_then(|n| n.parse::<u32>().ok())
            .filter(|n| (1..=24).contains(n))
        {
            VK_F1 as u32 + n - 1
        } else {
            return Err(format!("无法识别快捷键  {text}"));
        };
    }
    if key == 0 || (key < VK_F1 as u32 && mods == 0) {
        return Err("字母和数字需要搭配 Ctrl、Shift 或 Alt".into());
    }
    Ok((mods | MOD_NOREPEAT, key))
}
type Request = ([String; 3], mpsc::Sender<Result<(), String>>);
pub struct Keys {
    tx: mpsc::Sender<Request>,
    pub events: mpsc::Receiver<i32>,
}
impl Keys {
    pub fn set(&self, keys: [String; 3]) -> Result<(), String> {
        let (tx, rx) = mpsc::channel();
        self.tx.send((keys, tx)).map_err(|_| "快捷键服务已退出")?;
        rx.recv().map_err(|_| "快捷键服务已退出")?
    }
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Request>();
        let (send, events) = mpsc::channel();
        thread::spawn(move || unsafe {
            let mut active: Vec<(Combo, i32, usize)> = Vec::new();
            loop {
                match rx.recv_timeout(Duration::from_millis(25)) {
                    Ok((names, reply)) => {
                        let result = (|| {
                            if names.iter().all(String::is_empty) {
                                for (_, id, _) in active.drain(..) {
                                    UnregisterHotKey(null_mut(), id);
                                }
                                return Ok(());
                            }
                            let wanted = [parse(&names[0])?, parse(&names[1])?, parse(&names[2])?];
                            let mut pending = vec![];
                            for (i, &combo) in wanted.iter().enumerate() {
                                if wanted[..i].contains(&combo) {
                                    return Err("三个快捷键不能重复".to_string());
                                }
                            }
                            for (i, &combo) in wanted.iter().enumerate() {
                                if let Some(&(_, id, _)) = active.iter().find(|a| a.0 == combo) {
                                    pending.push((combo, id, i));
                                    continue;
                                }
                                let id = (1..=6)
                                    .find(|n| !active.iter().chain(&pending).any(|a| a.1 == *n))
                                    .unwrap();
                                if RegisterHotKey(null_mut(), id, combo.0, combo.1) == 0 {
                                    for (_, n, _) in pending {
                                        if !active.iter().any(|a| a.1 == n) {
                                            UnregisterHotKey(null_mut(), n);
                                        }
                                    }
                                    return Err(format!("{} 已被占用，请换一个快捷键", names[i]));
                                }
                                pending.push((combo, id, i));
                            }
                            for (_, id, _) in active.drain(..) {
                                if !pending.iter().any(|a| a.1 == id) {
                                    UnregisterHotKey(null_mut(), id);
                                }
                            }
                            active = pending;
                            Ok(())
                        })();
                        let _ = reply.send(result);
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    _ => (),
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) != 0 {
                    if let Some(a) = active.iter().find(|a| a.1 == msg.wParam as i32) {
                        let _ = send.send(a.2 as i32 + 1);
                    }
                }
            }
            for (_, id, _) in active {
                UnregisterHotKey(null_mut(), id);
            }
        });
        Self { tx, events }
    }
}
#[test]
fn shortcuts() {
    assert_eq!(parse("Ctrl+Shift+F"), parse("shift + ctrl + f"));
    assert_eq!(parse("F3").unwrap().1, VK_F3 as u32);
    for s in ["Ctrl", "Ctrl+Ctrl+A", "A", "F25", "Alt+X+Y"] {
        assert!(parse(s).is_err());
    }
}
#[test]
#[ignore = "temporarily registers test hotkeys"]
fn remap() {
    let k = Keys::new();
    let mut names = [
        "Ctrl+Shift+F18".into(),
        "Ctrl+Shift+F19".into(),
        "Ctrl+Shift+F20".into(),
    ];
    k.set(names.clone()).unwrap();
    names.swap(0, 1);
    k.set(names.clone()).unwrap();
    let other = Keys::new();
    assert!(other.set(names.clone()).is_err());
    names[0] = names[1].clone();
    assert!(k.set(names).is_err());
}
