use crate::config::Config;
use crate::shortcut_overlay::Stack;
use std::time::{Duration, Instant};
use windows::{
    Media::{
        Capture::{Frames::*, *},
        MediaProperties::MediaEncodingSubtypes,
    },
    Storage::Streams::{Buffer, DataReader},
};
use windows_capture::{monitor::Monitor, window::Window};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Dwm::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::GetCursorPos},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct Camera {
    capture: MediaCapture,
    reader: MediaFrameReader,
    frame: Vec<u8>,
    size: (usize, usize),
    last: Instant,
}
impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.reader.Close();
        let _ = self.capture.Close();
    }
}
impl Camera {
    fn open() -> Result<Self> {
        let capture = MediaCapture::new()?;
        let settings = MediaCaptureInitializationSettings::new()?;
        settings.SetStreamingCaptureMode(StreamingCaptureMode::Video)?;
        settings.SetMemoryPreference(MediaCaptureMemoryPreference::Cpu)?;
        settings.SetSharingMode(MediaCaptureSharingMode::SharedReadOnly)?;
        capture.InitializeWithSettingsAsync(&settings)?.join()?;
        let mut source = None;
        for entry in capture.FrameSources()? {
            let s = entry.Value()?;
            let info = s.Info()?;
            if info.SourceKind()? == MediaFrameSourceKind::Color {
                source = Some(s);
                if info.MediaStreamType()? == MediaStreamType::VideoPreview {
                    break;
                }
            }
        }
        let source = source.ok_or("未找到彩色摄像头")?;
        let reader = capture
            .CreateFrameReaderWithSubtypeAsync(&source, &MediaEncodingSubtypes::Bgra8()?)?
            .join()?;
        if reader.StartAsync()?.join()? != MediaFrameReaderStartStatus::Success {
            return Err("摄像头被占用".into());
        }
        let mut cam = Self {
            capture,
            reader,
            frame: vec![],
            size: (0, 0),
            last: Instant::now(),
        };
        while cam.frame.is_empty() {
            cam.refresh()?;
            if cam.frame.is_empty() {
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        Ok(cam)
    }
    fn refresh(&mut self) -> Result<()> {
        if !self.frame.is_empty() && self.last.elapsed() < Duration::from_millis(30) {
            return Ok(());
        }
        if let Ok(frame) = self.reader.TryAcquireLatestFrame() {
            let bitmap = frame.VideoMediaFrame()?.SoftwareBitmap()?;
            let (w, h) = (
                bitmap.PixelWidth()? as usize,
                bitmap.PixelHeight()? as usize,
            );
            if w == 0 || h == 0 || w > 16384 || h > 16384 {
                return Err("摄像头画面尺寸异常".into());
            }
            let buf = Buffer::Create((w * h * 4) as u32)?;
            bitmap.CopyToBuffer(&buf)?;
            self.frame.resize(w * h * 4, 0);
            DataReader::FromBuffer(&buf)?.ReadBytes(&mut self.frame)?;
            self.size = (w, h);
            self.last = Instant::now();
            bitmap.Close()?;
            frame.Close()?;
        } else if self.last.elapsed() > Duration::from_secs(5) {
            return Err("摄像头无画面".into());
        }
        Ok(())
    }
}

struct Canvas<'a> {
    data: &'a mut [u8],
    w: usize,
    h: usize,
}
impl Canvas<'_> {
    fn dot(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 4;
        self.data[i..i + 3].copy_from_slice(&c);
    }
    fn pip(&mut self, source: &[u8], (w, h): (usize, usize), corner: i32, size: i32) -> usize {
        let div = match size {
            1 => 5,
            2 => 3,
            _ => 4,
        };
        let width = (self.w / div).min(self.h / div * w / h).max(1);
        let height = (width * h / w).clamp(1, self.h);
        let margin = 12.min((self.w - width) / 2).min((self.h - height) / 2);
        let left = if matches!(corner, 2 | 4) {
            margin
        } else {
            self.w - width - margin
        };
        let top = if corner >= 3 {
            margin
        } else {
            self.h - height - margin
        };
        for y in 0..height {
            for x in 0..width {
                let i = ((top + y) * self.w + left + x) * 4;
                let j = (y * h / height * w + x * w / width) * 4;
                self.data[i..i + 4].copy_from_slice(&source[j..j + 4]);
            }
        }
        top
    }
    fn ring(&mut self, x: i32, y: i32, right: bool, ms: i32) {
        let r = 10 + ms / 14;
        for j in -r..=r {
            for i in -r..=r {
                if ((r - 4).pow(2)..=r * r).contains(&(i * i + j * j)) {
                    self.dot(
                        x + i,
                        y + j,
                        if right {
                            [26, 135, 255]
                        } else {
                            [255, 152, 28]
                        },
                    );
                }
            }
        }
    }
}
fn down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}
pub struct Effects {
    camera: Option<Camera>,
    target: Option<Window>,
    origin: (i32, i32),
    pressed: [bool; 2],
    ripple: Option<(Instant, i32, i32, bool)>,
    shortcuts: Stack,
    buffer: Vec<u8>,
}
impl Effects {
    pub fn new(
        cfg: &Config,
        target: Option<Window>,
        monitor: Option<Monitor>,
        area: Option<crate::desktop::Area>,
    ) -> Result<Self> {
        let mut origin = (0, 0);
        if cfg.clicks && target.is_none() {
            let m = if let Some(m) = monitor {
                m
            } else {
                Monitor::primary()?
            };
            let screen = crate::desktop::bounds(m).ok_or("显示器已断开，请重新选择录制区域")?;
            origin = (screen.left, screen.top);
            if let Some(crate::desktop::Area(x, y, _, _)) = area {
                origin.0 += x as i32;
                origin.1 += y as i32;
            }
        }
        let camera = if cfg.camera > 0 {
            Some(
                Camera::open()
                    .map_err(|e| format!("摄像头不可用，请检查权限或关闭画中画 ({e})"))?,
            )
        } else {
            None
        };
        Ok(Self {
            camera,
            target,
            origin,
            pressed: [false; 2],
            ripple: None,
            shortcuts: Stack::default(),
            buffer: vec![],
        })
    }
    pub fn pause(&mut self) {
        self.shortcuts.pause();
        self.ripple = None;
    }
    // Only startup requires a usable camera. During recording, release a failed
    // reader once and keep drawing the other overlays on the live screen.
    pub fn update_camera(&mut self) -> Result<()> {
        refresh_camera(&mut self.camera, Camera::refresh)
    }
    fn cursor(&self) -> Option<(i32, i32)> {
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) } == 0 {
            return None;
        }
        let (x, y) = if let Some(win) = self.target {
            let mut r = RECT::default();
            if unsafe {
                DwmGetWindowAttribute(
                    win.as_raw_hwnd(),
                    DWMWA_EXTENDED_FRAME_BOUNDS as _,
                    (&raw mut r).cast(),
                    std::mem::size_of::<RECT>() as u32,
                )
            } < 0
            {
                let rect = win.rect().ok()?;
                (rect.left, rect.top)
            } else {
                (r.left, r.top)
            }
        } else {
            self.origin
        };
        Some((p.x - x, p.y - y))
    }
    pub fn draw<'a>(&'a mut self, cfg: &Config, data: &'a [u8], w: u32, h: u32) -> &'a [u8] {
        if cfg.clicks {
            for (i, key) in [VK_LBUTTON, VK_RBUTTON].into_iter().enumerate() {
                let pressed = down(key);
                if pressed
                    && !self.pressed[i]
                    && let Some((x, y)) = self.cursor()
                    && (x as u32) < w
                    && (y as u32) < h
                {
                    self.ripple = Some((Instant::now(), x, y, i == 1));
                }
                self.pressed[i] = pressed;
            }
        }
        let shortcuts = cfg.combos
            && self.shortcuts.update(
                cfg,
                self.target.map(|w| w.as_raw_hwnd() as isize),
                w as usize,
            );
        if self
            .ripple
            .is_some_and(|(t, ..)| t.elapsed().as_millis() > 400)
        {
            self.ripple = None
        }
        if self.camera.is_none() && self.ripple.is_none() && !shortcuts {
            return data;
        }
        self.buffer.clear();
        self.buffer.extend_from_slice(data);
        let mut canvas = Canvas {
            data: &mut self.buffer,
            w: w as _,
            h: h as _,
        };
        let mut bottom = canvas.h;
        if let Some(cam) = self.camera.as_ref() {
            let top = canvas.pip(&cam.frame, cam.size, cfg.camera, cfg.cam_size);
            if cfg.camera == 2 {
                bottom = top;
            }
        }
        if let Some((t, x, y, right)) = self.ripple {
            canvas.ring(x, y, right, t.elapsed().as_millis() as i32);
        }
        if shortcuts {
            self.shortcuts.paint(
                canvas.data,
                canvas.w,
                bottom,
                cfg.key_style,
                cfg.key_duration,
                Instant::now(),
            );
        }
        &self.buffer
    }
}

fn refresh_camera<T>(
    camera: &mut Option<T>,
    refresh: impl FnOnce(&mut T) -> Result<()>,
) -> Result<()> {
    if let Some(reader) = camera.as_mut()
        && let Err(e) = refresh(reader)
    {
        *camera = None;
        return Err(e);
    }
    Ok(())
}

#[test]
fn disconnected_camera_is_disabled_once() {
    let mut camera = Some(());
    refresh_camera(&mut camera, |_| Ok(())).unwrap();
    assert!(refresh_camera(&mut camera, |_| Err("摄像头无画面".into())).is_err());
    assert!(camera.is_none());
    refresh_camera(&mut camera, |_| panic!("不应重复访问已断开的设备")).unwrap();
}

#[test]
fn overlays_clip_and_position() {
    let mut frame = vec![0; 160 * 90 * 4];
    let mut c = Canvas {
        w: 160,
        h: 90,
        data: &mut frame,
    };
    for (corner, x, y) in [(1, 140, 75), (2, 15, 75), (3, 140, 15), (4, 15, 15)] {
        for size in 0..3 {
            c.data.fill(0);
            c.pip(&[255; 4 * 4 * 3], (4, 3), corner, size);
            assert_eq!(c.data[(y * 160 + x) * 4], 255);
            assert_eq!(c.data[(45 * 160 + 80) * 4], 0);
        }
    }
    c.pip(&[255; 4 * 4 * 3], (4, 3), 1, 0);
    assert_eq!(c.data[(75 * 160 + 140) * 4], 255);
    assert_eq!(c.data[0], 0);
    c.ring(0, 0, false, 0);
    assert_eq!(c.data[8 * 4], 255);
}
