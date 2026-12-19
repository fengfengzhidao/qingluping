use crate::{audio::Audio, config::Config, desktop::Area};
use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{CroppedImageMut, Image, ImageRef},
};
use std::{
    io::{self, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
use windows_capture::{
    capture::{Context, GraphicsCaptureApiHandler},
    frame::Frame,
    graphics_capture_api::InternalCaptureControl,
    monitor::Monitor,
    settings::*,
    window::Window,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub enum Action {
    Stop,
    Pause(bool),
    Photo,
}
#[derive(Default)]
pub struct Options {
    pub system: bool,
    pub mic: crate::audio::Mic,
    pub encoder: i32,
    pub monitor: Option<Monitor>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Encoder {
    Nvenc,
    Qsv,
    Amf,
    Cpu,
}
impl Encoder {
    fn label(self) -> &'static str {
        match self {
            Self::Nvenc => "NVIDIA NVENC",
            Self::Qsv => "Intel QSV",
            Self::Amf => "AMD AMF",
            Self::Cpu => "CPU · x264",
        }
    }
    fn configure(self, cmd: &mut Command, cfg: &Config) {
        let scale = match cfg.resolution {
            1 => "scale='min(1920,iw)':'min(1080,ih)':force_original_aspect_ratio=decrease,",
            2 => "scale='min(1280,iw)':'min(720,ih)':force_original_aspect_ratio=decrease,",
            _ => "",
        };
        cmd.args([
            "-vf",
            &format!("{scale}pad=ceil(iw/2)*2:ceil(ih/2)*2"),
            "-g",
            &(cfg.frames() * 2).to_string(),
        ]);
        let q = match cfg.quality {
            1 => "17",
            2 => "26",
            _ => "21",
        };
        let args: &[&str] = match self {
            Self::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                q,
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
            ],
            Self::Qsv => &["-c:v", "h264_qsv", "-global_quality", q, "-pix_fmt", "nv12"],
            Self::Amf => &[
                "-c:v",
                "h264_amf",
                "-rc",
                "cqp",
                "-qp_i",
                match cfg.quality {
                    1 => "15",
                    2 => "24",
                    _ => "19",
                },
                "-qp_p",
                q,
                "-pix_fmt",
                "nv12",
            ],
            Self::Cpu => &[
                "-c:v", "libx264", "-preset", "veryfast", "-crf", q, "-pix_fmt", "yuv420p",
            ],
        };
        cmd.args(args);
    }
    // Test the actual dimensions and conversion path. Listing FFmpeg codecs alone
    // cannot detect missing drivers, unsupported sizes or exhausted GPU sessions.
    fn probe(self, w: u32, h: u32, cfg: &Config) -> Result<bool> {
        let mut cmd = raw_input(w, h, cfg.frames())?;
        self.configure(&mut cmd, cfg);
        let mut child = cmd.args(["-frames:v", "1", "-f", "null", "-"]).spawn()?;
        let sent = child
            .stdin
            .take()
            .unwrap()
            .write_all(&vec![0; w as usize * h as usize * 4]);
        let out = child.wait_with_output()?;
        Ok(sent.is_ok() && out.status.success())
    }
    fn choose(index: i32, mut probe: impl FnMut(Self) -> Result<bool>) -> Result<Self> {
        let choices = [Self::Nvenc, Self::Qsv, Self::Amf];
        for (i, c) in choices.into_iter().enumerate() {
            if (index == 0 || index == i as i32 + 1) && probe(c)? {
                return Ok(c);
            }
        }
        Ok(Self::Cpu)
    }
}
pub enum Event {
    Unavailable(Window),
    Encoder(String),
    Time(u64),
    Usage(String),
    Levels(f32, f32),
    Notice(String),
    Saved(PathBuf),
    Error(String),
}
struct Pixels {
    w: u32,
    h: u32,
    data: Vec<u8>,
}
// FFmpeg's rawvideo pipe has a fixed frame size. Keep WGC frames untouched
// for screenshots and only resample the composited video when sizes differ.
#[derive(Default)]
struct VideoCanvas {
    resizer: Resizer,
    image: Option<Image<'static>>,
    content: (u32, u32),
}
impl VideoCanvas {
    fn fit<'a>(
        &'a mut self,
        data: &'a [u8],
        (w, h): (u32, u32),
        (width, height): (u32, u32),
    ) -> io::Result<&'a [u8]> {
        if (w, h) == (width, height) {
            return Ok(data);
        }
        let scale = (width as f64 / w as f64).min(height as f64 / h as f64);
        let cw = (w as f64 * scale).round().clamp(1., width as f64) as u32;
        let ch = (h as f64 * scale).round().clamp(1., height as f64) as u32;
        let image = self
            .image
            .get_or_insert_with(|| Image::new(width, height, PixelType::U8x4));
        if self.content != (cw, ch) {
            image.buffer_mut().fill(0);
            self.content = (cw, ch);
        }
        let src = ImageRef::new(w, h, data, PixelType::U8x4).map_err(io::Error::other)?;
        let mut dst = CroppedImageMut::new(image, (width - cw) / 2, (height - ch) / 2, cw, ch)
            .map_err(io::Error::other)?;
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Interpolation(FilterType::Bilinear))
            .use_alpha(false);
        self.resizer
            .resize(&src, &mut dst, &options)
            .map_err(io::Error::other)?;
        Ok(image.buffer())
    }
}
type Latest = Arc<Mutex<Option<Arc<Pixels>>>>;
struct Source {
    latest: Latest,
    area: Option<Area>,
    scratch: Vec<u8>,
}
impl GraphicsCaptureApiHandler for Source {
    type Flags = (Latest, Option<Area>);
    type Error = io::Error;
    fn new(ctx: Context<Self::Flags>) -> io::Result<Self> {
        Ok(Self {
            latest: ctx.flags.0,
            area: ctx.flags.1,
            scratch: vec![],
        })
    }
    fn on_frame_arrived(&mut self, frame: &mut Frame, _: InternalCaptureControl) -> io::Result<()> {
        let (w, h) = (frame.width(), frame.height());
        if w == 0 || h == 0 {
            return Ok(());
        }
        let (buf, w, h) = match self.area {
            Some(Area(x, y, cw, ch)) if x + cw <= w && y + ch <= h => (
                frame
                    .buffer_crop(x, y, x + cw, y + ch)
                    .map_err(io::Error::other)?,
                cw,
                ch,
            ),
            Some(_) => return Err(io::Error::other("选区越界")),
            None => (frame.buffer().map_err(io::Error::other)?, w, h),
        };
        let data = buf.as_nopadding_buffer(&mut self.scratch).to_vec();
        *self.latest.lock().unwrap() = Some(Arc::new(Pixels { w, h, data }));
        Ok(())
    }
}

pub fn ffmpeg() -> Result<Command> {
    let local = std::env::current_exe()?.with_file_name("ffmpeg.exe");
    let mut cmd = Command::new(if local.exists() {
        local
    } else {
        "ffmpeg.exe".into()
    });
    cmd.creation_flags(0x08000000);
    Ok(cmd)
}
fn raw_input(w: u32, h: u32, fps: u64) -> Result<Command> {
    let mut cmd = ffmpeg()?;
    cmd.stdin(Stdio::piped()).stderr(Stdio::piped()).args([
        "-v",
        "error",
        "-n",
        "-f",
        "rawvideo",
        "-pixel_format",
        "bgra",
        "-video_size",
        &format!("{}x{}", w, h),
        "-framerate",
        &fps.to_string(),
        "-i",
        "pipe:0",
    ]);
    Ok(cmd)
}
fn encode(
    dir: &crate::config::Store,
    p: &Pixels,
    encoder: Option<Encoder>,
) -> Result<(PathBuf, std::process::Child)> {
    let ext = if encoder.is_none() { "png" } else { "mp4" };
    let path = dir.allocate(ext)?;
    let cfg = dir.get();
    let mut cmd = raw_input(p.w, p.h, cfg.frames())?;
    if let Some(enc) = encoder {
        enc.configure(&mut cmd, &cfg);
        cmd.args([
            "-movflags",
            "+hybrid_fragmented",
            "-frag_duration",
            "2000000",
            "-flush_packets",
            "1",
        ]);
    } else {
        cmd.args(["-frames:v", "1", "-pix_fmt", "rgb24", "-update", "1"]);
    }
    let child = cmd
        .arg(&path)
        .spawn()
        .map_err(|e| format!("无法启动 FFmpeg，检查安装路径 ({e})"))?;
    Ok((path, child))
}
pub fn finish(child: std::process::Child) -> Result<()> {
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(format!("编码失败 {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(())
}
fn snapshot(dir: &crate::config::Store, p: &Pixels) -> Result<PathBuf> {
    let (path, mut child) = encode(dir, p, None)?;
    let write = child.stdin.take().unwrap().write_all(&p.data);
    finish(child)?;
    write?;
    Ok(path)
}

// WGC discards the first frame after a size change while recreating its
// frame pool. A static window may not paint again unless asked to.
struct WindowResize {
    window: Window,
    size: (i32, i32),
    pending: Option<(Instant, std::sync::Weak<Pixels>)>,
}
impl WindowResize {
    fn size(window: Window) -> Option<(i32, i32)> {
        let rect = window.rect().ok()?;
        Some((rect.right - rect.left, rect.bottom - rect.top))
    }
    fn new(window: Window) -> Option<Self> {
        Some(Self {
            window,
            size: Self::size(window)?,
            pending: None,
        })
    }
    fn poll(&mut self, latest: &Latest) {
        let Some(size) = Self::size(self.window) else {
            return;
        };
        if self.size != size {
            self.size = size;
            self.pending = latest
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| (Instant::now(), Arc::downgrade(p)));
        }
        if let Some((changed, frame)) = &self.pending
            && changed.elapsed() >= Duration::from_millis(150)
        {
            if let Some(previous) = frame.upgrade()
                && latest
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, &previous))
                && !crate::desktop::minimized(&self.window)
            {
                unsafe {
                    windows_sys::Win32::Graphics::Gdi::InvalidateRect(
                        self.window.as_raw_hwnd(),
                        std::ptr::null(),
                        0,
                    );
                }
            }
            self.pending = None;
        }
    }
}

pub fn run(
    target: Option<Window>,
    area: Option<Area>,
    options: Options,
    photo: bool,
    dir: crate::config::Store,
    rx: Receiver<Action>,
    tx: Sender<Event>,
) -> Result<()> {
    let latest = Latest::default();
    let mut resize = target.and_then(WindowResize::new);
    macro_rules! start {
        ($item:expr) => {
            Source::start_free_threaded(Settings::new(
                $item,
                CursorCaptureSettings::Default,
                DrawBorderSettings::Default,
                SecondaryWindowSettings::Default,
                MinimumUpdateIntervalSettings::Default,
                DirtyRegionSettings::Default,
                ColorFormat::Bgra8,
                (latest.clone(), area),
            ))
        };
    }
    let control = match target {
        Some(win) => start!(win).map_err(|e| {
            let _ = tx.send(Event::Unavailable(win));
            format!("无法捕获该窗口 ({e})")
        })?,
        None => {
            let monitor = if let Some(m) = options.monitor {
                if !Monitor::enumerate()?.contains(&m) {
                    return Err("显示器已断开，请重新选择录制区域".into());
                }
                m
            } else {
                Monitor::primary()?
            };
            start!(monitor)?
        }
    };
    let result = (|| -> Result<()> {
        let start = Instant::now();
        let mut paused = false;
        let first = loop {
            if let Some(p) = latest.lock().unwrap().clone() {
                break p;
            }
            if start.elapsed() > Duration::from_secs(5) || control.is_finished() {
                if let Some(win) = target {
                    let _ = tx.send(Event::Unavailable(win));
                    return Err("该窗口没有画面，已从列表移除，请重新选择".into());
                }
                return Err("未收到显示器画面，请检查显示器状态".into());
            }
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(Action::Stop) => return Ok(()),
                Ok(Action::Pause(p)) => paused = p,
                _ => {}
            }
        };
        if photo {
            tx.send(Event::Saved(snapshot(&dir, &first)?)).ok();
            return Ok(());
        }
        let cfg = dir.get();
        let fps = cfg.frames();
        let enc = Encoder::choose(options.encoder, |enc| enc.probe(first.w, first.h, &cfg))?;
        let mut effects = crate::effects::Effects::new(&cfg, target, options.monitor, area)?;
        let mut audio = Audio::open(options.system, options.mic, &cfg)?;
        let label = if enc == Encoder::Cpu && options.encoder != 4 {
            "硬件不可用，已回退 CPU · x264"
        } else {
            enc.label()
        };
        tx.send(Event::Encoder(format!("{fps} FPS  ·  {label}")))
            .ok();
        let (path, mut child) = encode(&dir, &first, Some(enc))?;
        let cache = match audio.protect(&path) {
            Ok(cache) => cache,
            Err(e) => {
                drop(child.stdin.take());
                let _ = child.wait();
                return Err(format!("无法创建恢复缓存 ({e})").into());
            }
        };
        // One writer preserves numbering. Bound the queue because each pending
        // screenshot retains an entire uncompressed frame.
        let (photos, pending) = mpsc::sync_channel::<Arc<Pixels>>(2);
        let photo_dir = dir.clone();
        let events = tx.clone();
        let writer = std::thread::spawn(move || {
            for pixels in pending {
                let _ = events.send(match snapshot(&photo_dir, &pixels) {
                    Ok(f) => Event::Saved(f),
                    Err(e) => Event::Error(format!("截图保存失败 ({e})")),
                });
            }
        });
        let video_size = (first.w, first.h);
        drop(first);
        let mut canvas = VideoCanvas::default();
        audio.active(!paused);
        let mut input = child.stdin.take().unwrap();

        let mut count = 0u64;
        let mut next = Instant::now();
        let mut write = Ok(());
        // WGC may not deliver new frames on a static desktop. Repeat at the selected rate.
        loop {
            if control.is_finished() {
                break;
            }
            if let Some(resize) = &mut resize {
                resize.poll(&latest);
            }
            if !paused && Instant::now() >= next {
                let p = latest.lock().unwrap().clone().unwrap();
                if let Err(e) = effects.update_camera() {
                    let _ = tx.send(Event::Notice(format!(
                        "摄像头中断，已关闭画中画，继续录屏 ({e})"
                    )));
                }
                let frame = effects.draw(&cfg, &p.data, p.w, p.h);
                write = canvas
                    .fit(frame, (p.w, p.h), video_size)
                    .and_then(|frame| input.write_all(frame));
                if write.is_err() {
                    break;
                }
                if count.is_multiple_of(fps) {
                    tx.send(Event::Time(count / fps)).ok();
                    let size = path.metadata().map(|m| m.len()).unwrap_or_default();
                    use std::os::windows::ffi::OsStrExt;
                    let folder: Vec<_> = path
                        .parent()
                        .unwrap()
                        .as_os_str()
                        .encode_wide()
                        .chain([0])
                        .collect();
                    let mut free = 0;
                    let mut usage = format!("{:.1} MB", size as f64 / 1048576.);
                    if unsafe {
                        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                            folder.as_ptr(),
                            &mut free,
                            std::ptr::null_mut(),
                            std::ptr::null_mut(),
                        )
                    } != 0
                    {
                        usage.push_str(&format!("  /  可用 {:.1} GB", free as f64 / 1073741824.));
                    }
                    tx.send(Event::Usage(usage)).ok();
                }
                count += 1;
                write = audio.tick(count.saturating_sub(fps / 10), fps);
                if count.is_multiple_of((fps / 10).max(1)) {
                    audio.levels(&tx);
                }
                if write.is_err() {
                    break;
                }
                next += Duration::from_nanos(1_000_000_000 / fps);
            }
            let wait = if paused {
                Duration::from_millis(100)
            } else {
                next.saturating_duration_since(Instant::now())
            };
            match rx.recv_timeout(wait) {
                Ok(Action::Stop) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Ok(Action::Pause(value)) => {
                    audio.active(!value);
                    if value {
                        effects.pause();
                        write = audio.tick(count, fps);
                        if write.is_err() {
                            break;
                        }
                    }
                    paused = value;
                    next = Instant::now();
                }
                Ok(Action::Photo) => {
                    let pixels = latest.lock().unwrap().clone().unwrap();
                    if let Err(e) = photos.try_send(pixels) {
                        let msg = match e {
                            mpsc::TrySendError::Full(_) => "截图保存繁忙，请稍后再试",
                            mpsc::TrySendError::Disconnected(_) => "截图保存线程已退出",
                        };
                        let _ = tx.send(Event::Error(msg.into()));
                    }
                }
                _ => (),
            }
        }
        drop(effects);
        audio.active(false);
        drop(input);
        drop(photos);
        let encoded = finish(child);
        if writer.join().is_err() {
            let _ = tx.send(Event::Error("截图保存线程异常退出".into()));
        }
        encoded?;
        write?;
        if count == 0 {
            return Err("没有录到视频帧".into());
        }
        audio
            .mux(&path, count, fps)
            .map_err(|e| format!("声音合并失败，已保留无声视频 ({e})"))?;
        cache.complete();
        tx.send(Event::Saved(path)).ok();
        Ok(())
    })();
    if control.is_finished() {
        control.wait()?
    } else {
        control.stop()?
    }
    result
}

#[test]
fn resize_keeps_aspect_ratio_and_clears_bars() -> Result<()> {
    let mut canvas = VideoCanvas::default();
    let size = (12, 8);
    let original = vec![77; 12 * 8 * 4];
    assert!(std::ptr::eq(
        canvas.fit(&original, size, size)?,
        original.as_slice()
    ));
    for (w, h, left, top) in [(4, 4, 2, 0), (24, 8, 0, 2), (6, 4, 0, 0), (3, 6, 4, 0)] {
        let source = vec![180; w as usize * h as usize * 4];
        let frame = canvas.fit(&source, (w, h), size)?;
        assert_eq!(frame.len(), original.len());
        for (i, pixel) in frame.chunks_exact(4).enumerate() {
            let inside =
                (left..12 - left).contains(&(i % 12)) && (top..8 - top).contains(&(i / 12));
            assert_eq!(pixel, if inside { &[180; 4] } else { &[0; 4] });
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires an interactive WGC desktop"]
fn resize_window_while_recording() -> Result<()> {
    use std::{ptr::null_mut, thread};
    use windows_sys::{
        Win32::{Graphics::Gdi::UpdateWindow, UI::WindowsAndMessaging::*},
        w,
    };
    let dir = tempfile::tempdir()?;
    let store = crate::config::Store::test(dir.path().into());
    let (tx, rx) = mpsc::channel();
    let (events, updates) = mpsc::channel();
    // Capture only our own borderless white test window.
    let card = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            w!("轻录屏缩放测试"),
            WS_VISIBLE | WS_POPUP | 6,
            100,
            100,
            320,
            200,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        )
    };
    assert!(!card.is_null());
    let target = Window::from_raw_hwnd(card);
    let worker = thread::spawn(move || {
        run(
            Some(target),
            None,
            Options {
                encoder: 4,
                ..Default::default()
            },
            false,
            store,
            rx,
            events,
        )
    });
    let mut files = Vec::new();
    let start = Instant::now();
    let mut stopped = false;
    while !worker.is_finished() && start.elapsed() < Duration::from_secs(12) {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
        }
        for event in updates.try_iter() {
            match event {
                Event::Time(s @ (0 | 2)) => unsafe {
                    let (w, h) = if s == 0 { (200, 320) } else { (480, 160) };
                    SetWindowPos(
                        card,
                        null_mut(),
                        0,
                        0,
                        w,
                        h,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    UpdateWindow(card);
                },
                Event::Time(1) => tx.send(Action::Photo)?,
                Event::Time(3) => {
                    tx.send(Action::Photo)?;
                    tx.send(Action::Stop)?;
                    stopped = true;
                }
                Event::Saved(p) => files.push(p),
                Event::Error(e) => panic!("{e}"),
                _ => (),
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    drop(tx);
    unsafe {
        DestroyWindow(card);
    }
    worker.join().unwrap()?;
    files.extend(updates.try_iter().filter_map(|e| {
        if let Event::Saved(p) = e {
            Some(p)
        } else {
            None
        }
    }));
    assert!(stopped);
    assert_eq!(files.len(), 3);
    for (p, expected) in files
        .iter()
        .zip(["png,200,320", "png,480,160", "h264,320,200"])
    {
        let out = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,width,height",
                "-of",
                "csv=p=0",
            ])
            .arg(p)
            .output()?;
        let info = String::from_utf8_lossy(&out.stdout);
        println!("{}", info.trim());
        assert_eq!(info.trim(), expected);
    }
    Ok(())
}

#[test]
fn encode_odd_size_and_snapshot() -> Result<()> {
    let tmp = tempfile::Builder::new()
        .prefix("轻录屏 编码测试")
        .tempdir()?;
    let store = crate::config::Store::test(tmp.path().to_owned());
    let pixels = Pixels {
        w: 321,
        h: 201,
        data: vec![127; 321 * 201 * 4],
    };
    let png = snapshot(&store, &pixels)?;
    let (mp4, mut child) = encode(&store, &pixels, Some(Encoder::Cpu))?;
    child.stdin.take().unwrap().write_all(&pixels.data)?;
    finish(child)?;
    for (path, expected) in [(png, "png,321,201"), (mp4, "h264,322,202")] {
        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,width,height",
                "-of",
                "csv=p=0",
            ])
            .arg(path)
            .output()?;
        assert!(
            probe.status.success(),
            "{}",
            String::from_utf8_lossy(&probe.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&probe.stdout).trim(), expected);
    }
    Ok(())
}

#[test]
fn scaled_video_uses_selected_frame_rate() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = crate::config::Store::test(tmp.path().to_owned());
    store.save(Config {
        fps: 1,
        resolution: 2,
        quality: 2,
        ..store.get()
    })?;
    let pixels = Pixels {
        w: 1600,
        h: 900,
        data: vec![0; 1600 * 900 * 4],
    };
    let (mp4, mut child) = encode(&store, &pixels, Some(Encoder::Cpu))?;
    child.stdin.take().unwrap().write_all(&pixels.data)?;
    finish(child)?;
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=width,height,r_frame_rate",
            "-of",
            "csv=p=0",
        ])
        .arg(mp4)
        .output()?;
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1280,720,60/1");
    Ok(())
}

#[test]
fn interrupted_video_can_be_recovered() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let store = crate::config::Store::test(tmp.path().to_owned());
    store.save(Config {
        fps: 3,
        quality: 1,
        resolution: 2,
        ..store.get()
    })?;
    let p = Pixels {
        w: 160,
        h: 96,
        data: vec![64; 160 * 96 * 4],
    };
    let (path, mut child) = encode(&store, &p, Some(Encoder::Cpu))?;
    let _cache = Audio::default().protect(&path)?;
    let mut input = child.stdin.take().unwrap();
    for i in 0..135 {
        let mut data = p.data.clone();
        data[1] = i;
        input.write_all(&data)?;
    }
    child.kill()?;
    child.wait()?;
    drop(input);
    let before = std::fs::read(&path)?;
    let (tx, _) = std::sync::mpsc::channel();
    crate::audio::recover(store, tx)?;
    assert_eq!(std::fs::read(path)?, before);
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_name,r_frame_rate",
            "-of",
            "csv=p=0",
        ])
        .arg(tmp.path().join("录制_0002.mp4"))
        .output()?;
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "h264,15/1");
    Ok(())
}

#[test]
fn encoder_priority() {
    assert_eq!(
        Encoder::choose(0, |e| Ok(e == Encoder::Qsv)).unwrap(),
        Encoder::Qsv
    );
    assert_eq!(Encoder::choose(0, |_| Ok(false)).unwrap(), Encoder::Cpu);
    assert_eq!(
        Encoder::choose(3, |e| Ok(e != Encoder::Amf)).unwrap(),
        Encoder::Cpu
    );
    assert_eq!(Encoder::choose(4, |_| panic!()).unwrap(), Encoder::Cpu);
}
#[test]
#[ignore = "requires FFmpeg and a compatible GPU"]
fn gpu_probe() {
    let mut available = 0;
    for enc in [Encoder::Nvenc, Encoder::Qsv, Encoder::Amf, Encoder::Cpu] {
        let ok = enc.probe(1919, 1079, &Config::default()).unwrap();
        println!("{enc:?} {ok}");
        if enc == Encoder::Cpu {
            assert!(ok)
        } else if ok {
            available += 1;
        }
    }
    assert!(available > 0);
}
