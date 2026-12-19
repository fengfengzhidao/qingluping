use crate::{
    Panel,
    desktop::{Area, Region},
    sound_menu::Menu,
};
use windows_capture::monitor::Monitor;
use windows_sys::Win32::UI::WindowsAndMessaging::{MF_CHECKED, MF_SEPARATOR, MF_STRING};

pub enum Choice {
    Screen(Monitor, String),
    Application,
    Draw,
    Region(Region),
}

fn choices(area: Option<Region>) -> Result<Vec<Option<Choice>>, Box<dyn std::error::Error>> {
    let primary = Monitor::primary()?;
    let mut screens = Monitor::enumerate()?;
    screens.sort_by_key(|m| *m != primary);
    let mut items = vec![];
    for (i, m) in screens.into_iter().enumerate() {
        let name = if m == primary {
            "主显示器".into()
        } else {
            format!("显示器 {}", i + 1)
        };
        items.push(Some(Choice::Screen(
            m,
            format!("{name} · 全屏   {} × {}", m.width()?, m.height()?),
        )));
    }
    items.extend([None, Some(Choice::Application), Some(Choice::Draw)]);
    if let Some(a) = area {
        items.push(Some(Choice::Region(a)))
    }
    let (w, h) = (primary.width()?, primary.height()?);
    items.push(None);
    for (x, y) in [
        (640, 360),
        (800, 450),
        (1024, 576),
        (1280, 720),
        (1920, 1080),
        (640, 480),
        (800, 600),
        (1024, 768),
    ] {
        if x <= w && y <= h {
            items.push(Some(Choice::Region(Region {
                monitor: primary,
                area: Area((w - x) / 2, (h - y) / 2, x, y),
            })))
        }
    }
    Ok(items)
}
pub fn show(
    ui: &Panel,
    area: Option<Region>,
    monitor: Option<Monitor>,
) -> Result<Option<Choice>, Box<dyn std::error::Error>> {
    let menu = Menu::empty()?;
    let items = choices(area)?;
    let active = monitor.unwrap_or(Monitor::primary()?);
    let selected = ui.get_selected();
    let mut last = area;
    for (i, choice) in items.iter().enumerate() {
        let (text, checked) = match choice {
            None => {
                menu.append(0, "", MF_SEPARATOR)?;
                continue;
            }
            Some(Choice::Screen(m, label)) => (label.clone(), selected == 0 && *m == active),
            Some(Choice::Application) => (
                "选择应用窗口…".into(),
                selected > i32::from(area.is_some())
                    && selected < ui.get_targets().row_count() as i32,
            ),
            Some(Choice::Draw) => ("鼠标框选区域…".into(), false),
            Some(Choice::Region(Region {
                area: Area(_, _, w, h),
                ..
            })) => {
                let prev = last.take().is_some();
                (
                    if prev {
                        format!("上次选区   {w} × {h}")
                    } else {
                        format!("{w} × {h}")
                    },
                    prev && selected == 1,
                )
            }
        };
        menu.append(i + 1, &text, if checked { MF_CHECKED } else { MF_STRING })?;
    }
    let id = menu.popup(ui)?;
    Ok(id
        .checked_sub(1)
        .and_then(|i| items.into_iter().nth(i))
        .flatten())
}
use slint::Model;
#[test]
#[ignore = "requires interactive monitor"]
fn region_options() {
    let a = Region {
        monitor: Monitor::primary().unwrap(),
        area: Area(20, 10, 300, 200),
    };
    let options = choices(Some(a)).unwrap();
    assert!(matches!(options[0], Some(Choice::Screen(..))));
    assert!(
        options
            .iter()
            .any(|x| matches!(x,Some(Choice::Region(r)) if *r==a))
    );
    assert!(
        options
            .iter()
            .any(|x| matches!(x, Some(Choice::Application)))
    );
    assert!(options.iter().any(|x| matches!(x, Some(Choice::Draw))));
}
