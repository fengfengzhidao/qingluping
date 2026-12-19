use crate::config::Config;
use ab_glyph::{Font, FontArc, ScaleFont, point};
use font8x8::{BASIC_FONTS, UnicodeFonts};
use std::{
    collections::VecDeque,
    sync::{OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::*, WindowsAndMessaging::GetForegroundWindow,
};

fn rows(index: i32) -> usize {
    match index {
        1 => 1,
        2 => 2,
        3 => 4,
        4 => 5,
        _ => 3,
    }
}
fn duration(index: i32) -> Duration {
    Duration::from_secs(match index {
        1 => 1,
        2 => 2,
        3 => 5,
        _ => 3,
    })
}

fn down(key: u16) -> bool {
    unsafe { GetAsyncKeyState(key as i32) < 0 }
}

// Sample shortcuts independently of video FPS. Plain text never enters the queue.
#[derive(Default)]
struct Keys {
    held: u64,
}
impl Keys {
    fn poll(&mut self, pressed: impl Fn(u16) -> bool, mut emit: impl FnMut(String)) {
        let ctrl = pressed(VK_CONTROL);
        let alt = pressed(VK_MENU);
        let modified = (ctrl || alt) && !pressed(VK_RMENU);
        let mut held = 0;
        for (i, key) in (VK_F1..=VK_F24)
            .chain(0x41..=0x5a)
            .chain(0x30..=0x39)
            .chain([VK_TAB])
            .enumerate()
        {
            let function = (VK_F1..=VK_F24).contains(&key);
            if !(function || modified) || !pressed(key) {
                continue;
            }
            let mask = 1u64 << i;
            held |= mask;
            if self.held & mask != 0 {
                continue;
            }
            let name = if function {
                format!("F{}", key - VK_F1 + 1)
            } else if key == VK_TAB {
                "Tab".to_string()
            } else {
                (key as u8 as char).to_string()
            };
            emit(format!(
                "{}{}{}{}",
                if ctrl { "Ctrl+" } else { "" },
                if alt { "Alt+" } else { "" },
                if pressed(VK_SHIFT) { "Shift+" } else { "" },
                name
            ));
        }
        self.held = held;
    }
}

struct Sampler {
    stop: mpsc::Sender<()>,
    events: mpsc::Receiver<(Instant, String)>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Sampler {
    fn new(target: Option<isize>) -> Self {
        let (stop, rx) = mpsc::channel();
        let (tx, events) = mpsc::sync_channel(32);
        let worker = thread::spawn(move || {
            let mut keys = Keys::default();
            loop {
                if target.is_none_or(|t| unsafe { GetForegroundWindow() as isize == t }) {
                    keys.poll(down, |name| {
                        let _ = tx.try_send((Instant::now(), name));
                    });
                } else {
                    keys.held = 0;
                }
                if !matches!(
                    rx.recv_timeout(Duration::from_millis(8)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
        Self {
            stop,
            events,
            worker: Some(worker),
        }
    }
}
impl Drop for Sampler {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// Cache a grayscale text mask per press instead of rasterizing every frame.
struct Label {
    at: Instant,
    width: usize,
    mask: Vec<u8>,
}
fn font() -> Option<&'static FontArc> {
    static FONT: OnceLock<Option<FontArc>> = OnceLock::new();
    FONT.get_or_init(|| {
        let dir = std::path::PathBuf::from(std::env::var_os("SystemRoot")?).join("Fonts");
        ["segoeuib.ttf", "arialbd.ttf"]
            .iter()
            .find_map(|name| FontArc::try_from_vec(std::fs::read(dir.join(name)).ok()?).ok())
    })
    .as_ref()
}

impl Label {
    fn new(name: &str, at: Instant, size: usize) -> Self {
        let pad = size / 2;
        let h = size + pad;
        if let Some(font) = font() {
            let scaled = font.as_scaled(size as f32);
            let width = name
                .chars()
                .map(|c| scaled.h_advance(scaled.glyph_id(c)))
                .sum::<f32>()
                .ceil() as usize
                + pad * 2;
            let mut mask = vec![0; width * h];
            let mut x = pad as f32;
            for c in name.chars() {
                let mut glyph = scaled.scaled_glyph(c);
                glyph.position = point(x, (h as f32 + scaled.ascent() + scaled.descent()) / 2.);
                x += scaled.h_advance(glyph.id);
                if let Some(outline) = font.outline_glyph(glyph) {
                    let pos = outline.px_bounds().min;
                    outline.draw(|i, j, a| {
                        let x = (pos.x as i32 + i as i32) as usize;
                        let y = (pos.y as i32 + j as i32) as usize;
                        if x < width && y < h {
                            mask[y * width + x] = (a * 255.) as u8;
                        }
                    });
                }
            }
            return Self { at, width, mask };
        }
        let s = (size / 10).max(1);
        let width = name.len() * 8 * s + 2 * pad;
        let mut mask = vec![0; width * h];
        for (k, c) in name.chars().enumerate() {
            if let Some(glyph) = BASIC_FONTS.get(c) {
                for j in 0..8 * s {
                    for i in 0..8 * s {
                        if glyph[j / s] & (1 << (i / s)) != 0 {
                            mask[((h - 8 * s) / 2 + j) * width + pad + k * 8 * s + i] = 255;
                        }
                    }
                }
            }
        }
        Self { at, width, mask }
    }
}

#[derive(Default)]
pub struct Stack {
    sampler: Option<Sampler>,
    labels: VecDeque<Label>,
}
impl Stack {
    pub fn pause(&mut self) {
        self.sampler = None;
        self.labels.clear();
    }
    fn push(&mut self, name: &str, at: Instant, size: i32, limit: i32, width: usize) {
        let px = match size {
            1 => 18,
            2 => 32,
            _ => 24,
        };
        let px = px.min((width.saturating_sub(16) * 10 / (7 * name.len() + 10)).max(10));
        self.labels.push_front(Label::new(name, at, px));
        self.labels.truncate(rows(limit));
    }
    pub fn update(&mut self, cfg: &Config, target: Option<isize>, width: usize) -> bool {
        self.sampler.get_or_insert_with(|| Sampler::new(target));
        while let Some((at, name)) = self.sampler.as_ref().and_then(|s| s.events.try_recv().ok()) {
            self.push(&name, at, cfg.key_size, cfg.key_rows, width);
        }
        self.expire(Instant::now(), duration(cfg.key_duration));
        !self.labels.is_empty()
    }
    fn expire(&mut self, now: Instant, lifetime: Duration) {
        self.labels
            .retain(|l| now.saturating_duration_since(l.at) < lifetime);
    }
    pub fn paint(
        &self,
        data: &mut [u8],
        width: usize,
        bottom: usize,
        style: i32,
        lifetime: i32,
        now: Instant,
    ) {
        let (bg, fg, edge): ([u8; 3], [u8; 3], [u8; 3]) = match style {
            1 => ([35, 27, 20], [255; 3], [35, 27, 20]),
            2 => ([255; 3], [52, 36, 20], [255; 3]),
            _ => ([47, 35, 25], [255; 3], [240, 140, 27]),
        };
        let left = 16.min(width / 20);
        let floor = bottom.saturating_sub(16.min(bottom / 16));
        // During insertion the new row rises from below the stack. Clip it at the
        // lower margin so that it cannot draw over a camera in the same corner.
        let mut base = floor;
        for label in self.labels.iter().take(self.labels.len().saturating_sub(1)) {
            let progress = (now.saturating_duration_since(label.at).as_secs_f32() / 0.14).min(1.);
            let step = label.mask.len() / label.width + 5;
            base += (step as f32 * (1. - progress).powi(3)).round() as usize;
        }
        for label in &self.labels {
            let h = label.mask.len() / label.width;
            if base < h {
                break;
            }
            let age = now.saturating_duration_since(label.at);
            let fade = (duration(lifetime).saturating_sub(age).as_secs_f32() / 0.25).min(1.);
            let top = base - h;
            let w = label.width.min(width - left);
            for y in 0..h.min(floor.saturating_sub(top)) {
                for x in 0..w {
                    let dx = x.min(w - 1 - x);
                    let dy = y.min(h - 1 - y);
                    if dx + dy < 2 {
                        continue;
                    }
                    let border = style == 0 && (dx.min(dy) < 2 || dx + dy < 5);
                    let a = label.mask[y * label.width + x] as u32;
                    let opacity = (fade
                        * if border {
                            255.
                        } else if style == 0 {
                            180.
                        } else {
                            224.
                        }) as u32;
                    let offset = ((top + y) * width + left + x) * 4;
                    for k in 0..3 {
                        let old = data[offset + k] as u32;
                        let fill = if border { edge[k] } else { bg[k] } as u32;
                        let color = (old * (255 - opacity) + fill * opacity) / 255;
                        let ink = (a as f32 * fade) as u32;
                        data[offset + k] = ((color * (255 - ink) + fg[k] as u32 * ink) / 255) as u8;
                    }
                }
            }
            base = top.saturating_sub(5);
        }
    }
}

pub fn preview(style: i32, size: i32, limit: i32) -> slint::Image {
    let (w, h) = (300, 254);
    let mut buf = vec![255u8; w * h * 4];
    for (i, p) in buf.chunks_exact_mut(4).enumerate() {
        let t = (((i % w) + (h - i / w)) * 100 / (w + h)) as u8;
        p[..3].copy_from_slice(&[110 + t, 74 + t, 48 + t]);
    }
    let now = Instant::now();
    let mut stack = Stack::default();
    for name in ["F5", "Ctrl+A", "Ctrl+C", "Ctrl+V", "Ctrl+S"] {
        stack.push(name, now, size, limit, w);
    }
    stack.paint(&mut buf, w, h, style, 0, now + Duration::from_millis(200));
    for p in buf.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    slint::Image::from_rgba8(
        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&buf, w as _, h as _),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "生成快捷键叠加效果预览视频"]
    fn shortcut_demo() {
        use std::{io::Write, process::Stdio};
        let mut child = crate::engine::ffmpeg()
            .unwrap()
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pixel_format",
                "bgra",
                "-video_size",
                "640x360",
                "-framerate",
                "30",
                "-i",
                "pipe:0",
                "-c:v",
                "libx264",
                "-crf",
                "16",
                "-pix_fmt",
                "yuv420p",
                "target/shortcut-preview.mp4",
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut bg = vec![255; 640 * 360 * 4];
        for (i, p) in bg.chunks_exact_mut(4).enumerate() {
            let t = (((i % 640) + (360 - i / 640)) * 120 / 1000) as u8;
            p[..3].copy_from_slice(&[100 + t, 64 + t, 38 + t]);
        }
        let start = Instant::now();
        let mut s = Stack::default();
        for i in 0..180 {
            let at = start + Duration::from_millis(1000 * i / 30);
            s.expire(at, duration(0));
            if i % 18 == 0 && i < 90 {
                s.push(
                    ["Ctrl+A", "Ctrl+C", "Ctrl+V", "Ctrl+V", "Ctrl+Shift+S"][i as usize / 18],
                    at,
                    0,
                    0,
                    640,
                );
            }
            let mut frame = bg.clone();
            s.paint(&mut frame, 640, 360, 0, 0, at);
            input.write_all(&frame).unwrap();
        }
        drop(input);
        assert!(child.wait().unwrap().success());
    }

    #[test]
    fn held_and_repeated_shortcuts() {
        let mut keys = Keys::default();
        let mut seen = Vec::new();
        let mut sample = |pressed: &[u16]| keys.poll(|k| pressed.contains(&k), |s| seen.push(s));
        let c = b'C' as u16;
        sample(&[c]);
        sample(&[]);
        sample(&[VK_CONTROL, c]);
        sample(&[VK_CONTROL, c]);
        sample(&[VK_CONTROL]);
        sample(&[VK_CONTROL, c]);
        sample(&[VK_CONTROL, c, b'V' as u16]);
        sample(&[VK_MENU, VK_TAB]);
        sample(&[VK_F5]);
        assert_eq!(seen, ["Ctrl+C", "Ctrl+C", "Ctrl+V", "Alt+Tab", "F5"]);
    }

    #[test]
    fn newest_at_bottom_and_independent_expiration() {
        let mut stack = Stack::default();
        let start = Instant::now();
        let mut frame = vec![0; 320 * 200 * 4];
        for (n, name) in ["Ctrl+A", "Ctrl+C", "F5", "Ctrl+Shift+V"]
            .iter()
            .enumerate()
        {
            stack.push(
                name,
                start + Duration::from_millis(n as u64 * 400),
                0,
                0,
                320,
            );
        }
        assert_eq!(stack.labels.len(), 3);
        assert_eq!(
            stack.labels.front().unwrap().at,
            start + Duration::from_millis(1200)
        );
        let now = start + Duration::from_millis(1500);
        stack.paint(&mut frame, 320, 200, 0, 0, now);
        let at = |x: usize, y: usize| &frame[4 * (y * 320 + x)..4 * (y * 320 + x) + 3];
        // 36px rows, 5px gaps and a 12px bottom inset.
        assert_eq!(at(16, 160), [240, 140, 27]);
        assert_eq!(at(16, 119), [240, 140, 27]);
        assert_eq!(at(16, 78), [240, 140, 27]);
        assert_ne!(at(90, 160), [0; 3]);
        assert_eq!(at(90, 119), [0; 3]);
        assert_eq!(at(16, 195), [0; 3]);
        stack.expire(start + Duration::from_millis(3500), duration(0));
        assert_eq!(stack.labels.len(), 2);
        stack.expire(start + Duration::from_millis(4250), duration(0));
        assert!(stack.labels.is_empty());
    }

    #[test]
    fn styles_and_camera_clearance() {
        let now = Instant::now();
        for style in 0..3 {
            let mut s = Stack::default();
            for name in ["Ctrl+A", "Ctrl+Shift+F12"] {
                s.push(name, now, 2, 4, 144);
            }
            let mut frame = vec![0; 144 * 120 * 4];
            s.paint(
                &mut frame,
                144,
                60,
                style,
                0,
                now + Duration::from_millis(200),
            );
            assert!(frame[..60 * 144 * 4].iter().any(|&b| b != 0));
            assert!(frame[60 * 144 * 4..].iter().all(|&b| b == 0));
            s.pause();
            assert!(s.labels.is_empty());
        }
    }
}
