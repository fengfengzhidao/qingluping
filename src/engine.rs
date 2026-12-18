use crate::{audio::Audio, desktop::Area};
use std::{
    io::{self, Write},
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, Sender},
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
    fn configure(self, cmd: &mut Command) {
        cmd.args(["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2"]);
        let args: &[&str] = match self {
            Self::Nvenc => &[
                "-c:v",
                "h264_nvenc",
                "-preset",
                "p4",
                "-rc",
                "vbr",
                "-cq",
                "21",
                "-b:v",
                "0",
                "-pix_fmt",
                "yuv420p",
            ],
            Self::Qsv => &[
                "-c:v",
                "h264_qsv",
                "-global_quality",
                "21",
                "-pix_fmt",
                "nv12",
            ],
            Self::Amf => &[
                "-c:v", "h264_amf", "-rc", "cqp", "-qp_i", "19", "-qp_p", "21", "-pix_fmt", "nv12",
            ],
            Self::Cpu => &[
                "-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-pix_fmt", "yuv420p",
            ],
        };
        cmd.args(args);
    }
    // Test the actual dimensions and conversion path. Listing FFmpeg codecs alone
    // cannot detect missing drivers, unsupported sizes or exhausted GPU sessions.
    fn probe(self, w: u32, h: u32) -> Result<bool> {
        let mut cmd = raw_input(w, h)?;
        self.configure(&mut cmd);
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
    Saved(PathBuf),
    Error(String),
}
struct Pixels {
    w: u32,
    h: u32,
    data: Vec<u8>,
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
fn raw_input(w: u32, h: u32) -> Result<Command> {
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
        "30",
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
    let mut cmd = raw_input(p.w, p.h)?;
    if let Some(enc) = encoder {
        enc.configure(&mut cmd);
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
        let enc = Encoder::choose(options.encoder, |enc| enc.probe(first.w, first.h))?;
        let mut audio = Audio::open(options.system, options.mic)?;
        let label = if enc == Encoder::Cpu && options.encoder != 4 {
            "硬件不可用，已回退 CPU · x264"
        } else {
            enc.label()
        };
        tx.send(Event::Encoder(label.into())).ok();
        let (path, mut child) = encode(&dir, &first, Some(enc))?;
        audio.active(!paused);
        let mut input = child.stdin.take().unwrap();

        let mut count = 0u64;
        let mut next = Instant::now();
        let mut write = Ok(());
        // WGC may not deliver new frames on a static desktop. Repeat the latest at 30 Hz.
        loop {
            if control.is_finished() {
                break;
            }
            let p = latest.lock().unwrap().clone().unwrap();
            if (p.w, p.h) != (first.w, first.h) {
                break;
            }
            if !paused && Instant::now() >= next {
                write = input.write_all(&p.data);
                if write.is_err() {
                    break;
                }
                if count.is_multiple_of(30) {
                    tx.send(Event::Time(count / 30)).ok();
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
                write = audio.tick(count.saturating_sub(3));
                if write.is_err() {
                    break;
                }
                next += Duration::from_nanos(1_000_000_000 / 30);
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
                        write = audio.tick(count);
                        if write.is_err() {
                            break;
                        }
                    }
                    paused = value;
                    next = Instant::now();
                }
                Ok(Action::Photo) => {
                    tx.send(match snapshot(&dir, &p) {
                        Ok(f) => Event::Saved(f),
                        Err(e) => Event::Error(e.to_string()),
                    })
                    .ok();
                }
                _ => (),
            }
        }
        audio.active(false);
        drop(input);
        finish(child)?;
        write?;
        if count == 0 {
            return Err("没有录到视频帧".into());
        }
        audio
            .mux(&path, count)
            .map_err(|e| format!("声音合并失败，已保留无声视频 ({e})"))?;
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
        let ok = enc.probe(1919, 1079).unwrap();
        println!("{enc:?} {ok}");
        if enc == Encoder::Cpu {
            assert!(ok)
        } else if ok {
            available += 1;
        }
    }
    assert!(available > 0);
}
