use crate::{
    Chooser, Panel, Target, WindowRow,
    desktop::{self, Area, Region},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::{ComponentHandle, Model, ModelRc, VecModel};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT, SIZE},
    Graphics::Dwm::*,
};

struct Thumbnail(isize);
impl Drop for Thumbnail {
    fn drop(&mut self) {
        unsafe {
            DwmUnregisterThumbnail(self.0);
        }
    }
}
impl Thumbnail {
    fn open(dest: HWND, src: Target) -> Option<Self> {
        let mut id = 0;
        let hr = unsafe { DwmRegisterThumbnail(dest, src.as_raw_hwnd(), &mut id) };
        (hr >= 0).then(|| Self(id))
    }
    fn place(&self, y: f32, dpi: f32) -> bool {
        let mut size = SIZE::default();
        if unsafe { DwmQueryThumbnailSourceSize(self.0, &mut size) } < 0
            || size.cx <= 0
            || size.cy <= 0
        {
            return false;
        }
        let (w, h) = (size.cx as f32, size.cy as f32);
        let scale = (142. / w).min(78. / h);
        let x = 27. + (142. - w * scale) / 2.;
        let top = y + 10. + (78. - h * scale) / 2.;
        let bottom = top + h * scale;
        let px = |v: f32| (v * dpi).round() as i32;
        // DWM draws above the Slint surface. Crop both rectangles at scroll boundaries.
        let t = top.max(86.);
        let b = bottom.min(510.);
        if px(b) <= px(t) {
            return false;
        }
        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_VISIBLE
                | DWM_TNP_RECTDESTINATION
                | DWM_TNP_RECTSOURCE
                | DWM_TNP_OPACITY,
            rcDestination: RECT {
                left: px(x),
                right: px(x + w * scale),
                top: px(t),
                bottom: px(b),
            },
            rcSource: RECT {
                left: 0,
                right: size.cx,
                top: ((t - top) / scale).round() as i32,
                bottom: (((b - top) / scale).round() as i32).min(size.cy),
            },
            fVisible: 1,
            opacity: 255,
            ..Default::default()
        };
        unsafe { DwmUpdateThumbnailProperties(self.0, &props) >= 0 }
    }
}
struct Entry {
    source: Target,
    minimized: bool,
    top: Option<f32>,
    preview: Option<Thumbnail>,
}
type Entries = Rc<RefCell<Vec<Entry>>>;

fn update(d: &Chooser, entries: &Entries, check: bool) {
    if !d.window().is_visible() {
        return;
    }
    if check {
        let changed = entries.borrow().iter().any(|e| !desktop::listed(&e.source));
        if changed {
            let current = entries
                .borrow()
                .get(d.get_current() as usize)
                .map(|e| e.source);
            let remaining = entries
                .borrow()
                .iter()
                .map(|e| e.source)
                .filter(desktop::listed)
                .collect();
            populate(d, entries, remaining, current);
            return;
        }
    }
    let handle = d.window().window_handle();
    let Ok(window) = handle.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(native) = window.as_raw() else {
        return;
    };
    let dpi = d.window().scale_factor();
    let model = d.get_rows();
    let mut changes = vec![];
    for (i, e) in entries.borrow_mut().iter_mut().enumerate() {
        if check {
            e.minimized = desktop::minimized(&e.source);
        }
        let Some(y) = e.top else { continue };
        if e.minimized || y + 88. <= 86. || y + 10. >= 510. {
            e.preview = None;
        } else {
            if e.preview.is_none() {
                e.preview = Thumbnail::open(native.hwnd.get() as HWND, e.source);
            }
            if let Some(p) = &e.preview
                && !p.place(y, dpi)
            {
                e.preview = None;
            }
        }
        if let Some(mut row) = model.row_data(i)
            && (row.ready != e.preview.is_some() || row.minimized != e.minimized)
        {
            row.ready = e.preview.is_some();
            row.minimized = e.minimized;
            changes.push((i, row));
        }
    }
    for (i, row) in changes {
        model.set_row_data(i, row);
    }
}

fn populate(d: &Chooser, entries: &Entries, targets: Vec<Target>, active: Option<Target>) {
    let mut rows = vec![];
    let mut items = vec![];
    d.set_current(-1);
    for source in targets {
        let Ok(title) = source.title() else { continue };
        if title.trim().is_empty() {
            continue;
        }
        if Some(source) == active {
            d.set_current(rows.len() as i32);
        }
        let app = if source.process_id().ok() == Some(std::process::id()) {
            "轻录屏".into()
        } else {
            source.process_name().unwrap_or_else(|_| "应用窗口".into())
        };
        let minimized = desktop::minimized(&source);
        let app = app
            .strip_suffix(".exe")
            .or_else(|| app.strip_suffix(".EXE"))
            .unwrap_or(&app);
        rows.push(WindowRow {
            minimized,
            title: title.into(),
            app: app.into(),
            ready: false,
        });
        items.push(Entry {
            minimized,
            source,
            top: None,
            preview: None,
        });
    }
    // Slint may reuse delegates whose positions did not change on refresh.
    for (next, previous) in items.iter_mut().zip(entries.borrow().iter()) {
        next.top = previous.top;
    }
    d.set_rows(ModelRc::default());
    entries.replace(items);
    d.set_scroll(0.);
    d.set_rows(ModelRc::new(VecModel::from(rows)));
}

pub struct Selector {
    pub dialog: Chooser,
    entries: Entries,
    _timer: slint::Timer,
}
impl Selector {
    #[cfg(test)]
    pub fn preview_test(&self, a: Target, b: Target) {
        populate(
            &self.dialog,
            &self.entries,
            vec![a, b, a, b, a, b, a, b],
            Some(b),
        );
        let model = self.dialog.get_rows();
        let mut row = model.row_data(0).unwrap();
        row.title="轻录屏 · 这是一个超过二十四个字符的窗口标题，用于验证中文长标题可以自动换行，并且完整显示最后的文字。".into();
        model.set_row_data(0, row);
        self.dialog.set_current(1);
        self.dialog.set_region("选区 800 × 450".into());
        self.dialog.show().unwrap();
    }
    pub fn new() -> Result<Self, slint::PlatformError> {
        let dialog = Chooser::new()?;
        let entries = Entries::default();
        let dirty = Rc::new(Cell::new(true));
        let changed = dirty.clone();
        let items = entries.clone();
        dialog.on_position(move |i, y| {
            if let Some(row) = items.borrow_mut().get_mut(i as usize) {
                row.top = Some(y);
                changed.set(true);
            }
        });
        let timer = slint::Timer::default();
        let weak = dialog.as_weak();
        let items = entries.clone();
        let last = Cell::new(std::time::Instant::now());
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(32),
            move || {
                if let Some(d) = weak.upgrade()
                    && d.window().is_visible()
                {
                    let check = last.get().elapsed() >= Duration::from_millis(600);
                    if check {
                        last.set(std::time::Instant::now());
                    }
                    if dirty.replace(false) || check {
                        update(&d, &items, check);
                    }
                }
            },
        );
        Ok(Self {
            dialog,
            entries,
            _timer: timer,
        })
    }
    pub fn open(&self, ui: &Panel, area: Option<Region>, list: &[Target], failed: &[Target]) {
        let offset = 1 + usize::from(area.is_some());
        let active = (ui.get_selected() as usize)
            .checked_sub(offset)
            .and_then(|i| list.get(i))
            .copied();

        self.dialog.set_notice("".into());
        self.dialog.set_region(
            area.map(
                |Region {
                     area: Area(_, _, w, h),
                     ..
                 }| format!("选区 {w} × {h}"),
            )
            .unwrap_or_default()
            .into(),
        );
        populate(
            &self.dialog,
            &self.entries,
            crate::windows_for_capture(failed),
            active,
        );
        if self.dialog.show().is_ok() {
            ui.set_editing(true);
        } else {
            ui.set_info("无法打开窗口选择器".into());
        }
    }
    pub fn attach(
        &self,
        ui: &Panel,
        area: Rc<Cell<Option<Region>>>,
        list: Rc<RefCell<Vec<Target>>>,
        failed: Rc<RefCell<Vec<Target>>>,
    ) {
        let parent = ui.as_weak();
        let entries = self.entries.clone();
        let close = self.dialog.as_weak();
        self.dialog.window().on_close_requested(move || {
            if let Some(d) = close.upgrade() {
                d.set_rows(ModelRc::default());
            }
            entries.borrow_mut().clear();
            if let Some(ui) = parent.upgrade() {
                ui.set_editing(false);
            }
            slint::CloseRequestResponse::HideWindow
        });
        let weak = self.dialog.as_weak();
        let parent = ui.as_weak();
        let entries = self.entries.clone();
        self.dialog.on_choose(move |id| {
            let (Some(ui), Some(d)) = (parent.upgrade(), weak.upgrade()) else {
                return;
            };
            let offset = 1 + usize::from(area.get().is_some());
            d.set_notice("".into());
            if id == -4 {
                let active = (ui.get_selected() as usize)
                    .checked_sub(offset)
                    .and_then(|i| list.borrow().get(i).copied());
                failed.borrow_mut().clear();
                populate(
                    &d,
                    &entries,
                    crate::windows_for_capture(&failed.borrow()),
                    active,
                );
                return;
            }
            if id >= 0 {
                let Some(src) = entries.borrow().get(id as usize).map(|e| e.source) else {
                    return;
                };
                if !desktop::restore_target(&src) {
                    d.set_notice("无法还原，请手动打开窗口后重试".into());
                    populate(
                        &d,
                        &entries,
                        crate::windows_for_capture(&failed.borrow()),
                        None,
                    );
                    return;
                }
                let mut windows = list.borrow_mut();
                let index = if let Some(i) = windows.iter().position(|w| *w == src) {
                    i
                } else {
                    windows.push(src);
                    windows.len() - 1
                };
                let labels = ui.get_targets();
                let mut names: Vec<_> = labels.iter().take(offset).collect();
                names.extend(windows.iter().map(|w| w.title().unwrap_or_default().into()));
                ui.set_targets(ModelRc::new(VecModel::from(names)));
                ui.set_selected((offset + index) as i32);
            } else if id == -1 {
                ui.set_selected(0);
            } else if id == -2 && area.get().is_some() {
                ui.set_selected(1);
            }
            entries.borrow_mut().clear();
            d.set_rows(ModelRc::default());
            let _ = d.hide();
            ui.set_editing(false);
            ui.set_info("".into());
            if id == -3 {
                ui.invoke_action(5);
            }
        });
    }
}
