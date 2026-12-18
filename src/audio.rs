use crate::engine::{Action, Event};
use cpal::{
    Sample, SampleFormat, Stream,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::{
    collections::VecDeque,
    io::{self, Write},
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
};
use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Default)]
struct Input {
    samples: VecDeque<[i16; 2]>,
    error: Option<String>,
    active: bool,
    epoch: Option<std::time::Instant>,
    consumed: u64,
}
#[derive(Default)]
pub enum Mic {
    #[default]
    Off,
    Default,
    Selected(cpal::Device),
}

// CPAL caches a WASAPI enumerator for the entire process. Keep COM alive
// across short-lived WGC and audio threads for that same lifetime.
fn keep_com_alive() -> Result<()> {
    static INIT: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    let hr = *INIT.get_or_init(|| unsafe {
        let mut cookie = std::ptr::null_mut();
        windows_sys::Win32::System::Com::CoIncrementMTAUsage(&mut cookie)
    });
    if hr < 0 {
        return Err(format!("COM 初始化失败 {hr:#x}").into());
    }
    Ok(())
}
pub fn inputs() -> Result<Vec<(String, cpal::Device)>> {
    keep_com_alive()?;
    let mut list = Vec::new();
    for device in cpal::default_host().input_devices()? {
        let name = device.name().unwrap_or_else(|_| "未命名音频输入".into());
        list.push((name, device));
    }
    Ok(list)
}

pub fn same_device(a: &cpal::Device, b: &cpal::Device) -> bool {
    use cpal::platform::DeviceInner;
    match (a.as_inner(), b.as_inner()) {
        (DeviceInner::Wasapi(x), DeviceInner::Wasapi(y)) => x == y,
        #[allow(unreachable_patterns)]
        _ => false,
    }
}

struct Track {
    queue: Arc<Mutex<Input>>,
    stream: Option<Stream>,
    rate: u64,
    file: NamedTempFile,
    written: u64,
}
impl Track {
    fn open(system: bool, device: cpal::Device) -> Result<Self> {
        let config = if system {
            device.default_output_config()?
        } else {
            device.default_input_config()?
        };
        let rate = config.sample_rate().0 as u64;
        let channels = config.channels() as usize;
        let queue = Arc::new(Mutex::new(Input::default()));
        let data = queue.clone();
        let errors = queue.clone();
        let stream = device.build_input_stream_raw(
            &config.config(),
            config.sample_format(),
            move |buf, _| {
                let mut q = data.lock().unwrap();
                if !q.active {
                    return;
                }
                // Align a resumed loopback stream with elapsed time after silent gaps.
                let elapsed = (q.epoch.unwrap().elapsed().as_secs_f64() * rate as f64) as u64;
                let queued_end = q.consumed + q.samples.len() as u64;
                let gap = elapsed.saturating_sub(queued_end + (buf.len() / channels) as u64);
                if gap > rate / 40 {
                    let len = q.samples.len() + gap.min(rate) as usize;
                    q.samples.resize(len, [0, 0]);
                }
                macro_rules! collect {
                    ($ty:ty) => {{
                        for frame in buf.as_slice::<$ty>().unwrap().chunks_exact(channels) {
                            let l = frame[0].to_sample::<i16>();
                            let r = frame.get(1).map_or(l, |v| v.to_sample::<i16>());
                            q.samples.push_back([l, r]);
                        }
                    }};
                }
                match buf.sample_format() {
                    SampleFormat::F32 => collect!(f32),
                    SampleFormat::I16 => collect!(i16),
                    SampleFormat::I32 => collect!(i32),
                    SampleFormat::U16 => collect!(u16),
                    _ => q.error = Some("不支持的音频采样格式".into()),
                }
                while q.samples.len() > rate as usize * 2 {
                    q.samples.pop_front();
                }
            },
            move |e| errors.lock().unwrap().error = Some(e.to_string()),
            None,
        )?;
        stream.play()?;
        Ok(Self {
            queue,
            stream: Some(stream),
            rate,
            file: NamedTempFile::new()?,
            written: 0,
        })
    }

    // Use video frame count as the clock. WASAPI loopback sends no packets during silence.
    fn flush_to(&mut self, end: u64) -> io::Result<()> {
        let mut buf = Vec::new();
        let mut q = self.queue.lock().unwrap();
        if let Some(err) = q.error.take() {
            return Err(io::Error::other(err));
        }
        while self.written < end {
            let [l, r] = q.samples.pop_front().unwrap_or_default();
            buf.extend(l.to_le_bytes());
            buf.extend(r.to_le_bytes());
            self.written += 1;
            q.consumed += 1;
        }
        drop(q);
        self.file.write_all(&buf)
    }
}

#[derive(Default)]
pub struct Audio(Vec<Track>);
impl Audio {
    pub fn open(system: bool, mic: Mic) -> Result<Self> {
        keep_com_alive()?;
        let host = cpal::default_host();
        let mut tracks = Vec::new();
        if system {
            let device = host.default_output_device().ok_or("没有默认播放设备")?;
            tracks.push(Track::open(true, device).map_err(|e| format!("系统声音不可用 ({e})"))?);
        }
        let device = match mic {
            Mic::Off => None,
            Mic::Default => Some(host.default_input_device().ok_or("没有默认麦克风")?),
            Mic::Selected(device) => Some(device),
        };
        if let Some(device) = device {
            tracks.push(
                Track::open(false, device)
                    .map_err(|e| format!("麦克风不可用，请刷新并重新选择 ({e})"))?,
            );
        }
        Ok(Self(tracks))
    }
    pub fn active(&self, on: bool) {
        for track in &self.0 {
            let mut q = track.queue.lock().unwrap();
            q.active = on;
            if on {
                q.samples.clear();
                q.epoch = Some(std::time::Instant::now());
                q.consumed = 0;
            }
        }
    }
    pub fn tick(&mut self, frames: u64) -> io::Result<()> {
        for t in &mut self.0 {
            t.flush_to(frames * t.rate / 30)?
        }
        Ok(())
    }
    fn add_inputs(&self, cmd: &mut std::process::Command, first: usize) {
        for track in &self.0 {
            cmd.args([
                "-f",
                "s16le",
                "-ac",
                "2",
                "-ar",
                &track.rate.to_string(),
                "-i",
            ])
            .arg(track.file.path());
        }
        if self.0.len() == 2 {
            cmd.args([
                "-filter_complex",
                &format!(
                    "[{first}:a][{}:a]amix=inputs=2:duration=longest[a]",
                    first + 1
                ),
                "-map",
                "[a]",
            ]);
        } else {
            cmd.args(["-map", &format!("{first}:a")]);
        }
    }
    fn flush_elapsed(&mut self, elapsed: Duration) -> Result<()> {
        for t in &mut self.0 {
            t.flush_to((elapsed.as_nanos() * t.rate as u128 / 1_000_000_000) as u64)?;
        }
        Ok(())
    }
    fn export(&self, path: &Path, format: Format, settings: &crate::config::Config) -> Result<()> {
        let mut cmd = crate::engine::ffmpeg()?;
        cmd.stdin(Stdio::null()).args(["-v", "error", "-n"]);
        self.add_inputs(&mut cmd, 0);
        cmd.args(["-vn", "-ar", &settings.sample_rate().to_string()]);
        match format {
            Format::Mp3 => cmd.args([
                "-c:a",
                "libmp3lame",
                "-b:a",
                &format!("{}k", settings.kbps()),
            ]),
            Format::Wav => cmd.args(["-c:a", "pcm_s16le", "-rf64", "auto"]),
            Format::Flac => cmd.args(["-c:a", "flac"]),
        };
        crate::engine::finish(cmd.arg(path).spawn()?)
    }
    pub fn mux(mut self, video: &Path, frames: u64) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        self.active(false);
        for t in &mut self.0 {
            t.stream.take();
        }
        self.tick(frames)?;
        let dir = tempfile::tempdir_in(video.parent().unwrap())?;
        let output = dir.path().join("mixed.mp4");
        let mut cmd = crate::engine::ffmpeg()?;
        cmd.stdin(Stdio::null())
            .args(["-v", "error", "-i"])
            .arg(video);
        self.add_inputs(&mut cmd, 1);
        cmd.args(["-map", "0:v"]);
        crate::engine::finish(
            cmd.args([
                "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "48000",
            ])
            .arg(&output)
            .spawn()?,
        )?;
        std::fs::rename(output, video)?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub enum Format {
    Mp3,
    Wav,
    Flac,
}
impl Format {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Wav,
            2 => Self::Flac,
            _ => Self::Mp3,
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Flac => "flac",
        }
    }
}

pub fn record(
    system: bool,
    mic: Mic,
    format: Format,
    store: crate::config::Store,
    rx: Receiver<Action>,
    tx: Sender<Event>,
) -> Result<()> {
    let folder = store.folder()?;
    let temp = tempfile::tempdir_in(folder)?;
    let mut audio = Audio::open(system, mic)?;
    let elapsed = audio.capture(rx, &tx)?;
    for track in &mut audio.0 {
        track.stream.take();
    }
    if elapsed.is_zero() {
        return Ok(());
    }
    let extension = format.ext();
    let path = store.allocate(extension)?;
    let output = temp.path().join(format!("audio.{extension}"));
    audio.export(&output, format, &store.get())?;
    if path.try_exists()? {
        return Err("保存时文件名已被占用".into());
    }
    std::fs::rename(output, &path)?;
    let _ = tx.send(Event::Saved(path));
    Ok(())
}
impl Audio {
    fn capture(&mut self, rx: Receiver<Action>, tx: &Sender<Event>) -> Result<Duration> {
        if self.0.is_empty() {
            return Err("请选择系统声音或麦克风".into());
        }
        let mut elapsed = Duration::ZERO;
        let mut paused = false;
        let mut last = Instant::now();
        let mut shown = None;
        self.active(true);
        loop {
            let action = rx.recv_timeout(Duration::from_millis(30));
            let now = Instant::now();
            if !paused {
                elapsed += now - last;
            }
            last = now;
            if shown != Some(elapsed.as_secs()) {
                shown = Some(elapsed.as_secs());
                let _ = tx.send(Event::Time(elapsed.as_secs()));
            }
            match action {
                Ok(Action::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Action::Pause(value)) if value != paused => {
                    self.active(!value);
                    self.flush_elapsed(elapsed)?;
                    paused = value;
                }
                _ if !paused => {
                    self.flush_elapsed(elapsed.saturating_sub(Duration::from_millis(100)))?
                }
                _ => (),
            }
        }
        self.active(false);
        self.flush_elapsed(elapsed)?;
        Ok(elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_pause() -> Result<()> {
        use std::{sync::mpsc, thread};
        let queue = Arc::new(Mutex::new(Input::default()));
        let mut audio = Audio(vec![Track {
            queue: queue.clone(),
            stream: None,
            rate: 48000,
            file: NamedTempFile::new()?,
            written: 0,
        }]);
        let (commands, rx) = mpsc::channel();
        let (tx, events) = mpsc::channel();
        let driver = thread::spawn(move || {
            events.recv().unwrap();
            thread::sleep(Duration::from_millis(80));
            commands.send(Action::Pause(true)).unwrap();
            thread::sleep(Duration::from_millis(200));
            assert!(!queue.lock().unwrap().active);
            commands.send(Action::Pause(false)).unwrap();
            thread::sleep(Duration::from_millis(80));
            commands.send(Action::Stop).unwrap();
        });
        let start = Instant::now();
        let duration = audio.capture(rx, &tx)?;
        driver.join().unwrap();
        assert!(start.elapsed() - duration > Duration::from_millis(140));
        assert!(duration >= Duration::from_millis(120));
        assert_eq!(
            audio.0[0].written,
            (duration.as_nanos() * 48000 / 1_000_000_000) as u64
        );
        Ok(())
    }
    #[test]
    fn two_tones() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.mp4");
        crate::engine::finish(
            crate::engine::ffmpeg()?
                .args([
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=size=320x200:rate=30:duration=1",
                    "-c:v",
                    "libx264",
                ])
                .arg(&path)
                .spawn()?,
        )?;
        let mut audio = Audio::default();
        for (rate, freq) in [(44100, 440.), (48000, 880.)] {
            let mut input = Input::default();
            for i in 0..rate {
                let v =
                    ((i as f64 * freq * std::f64::consts::TAU / rate as f64).sin() * 16000.) as i16;
                input.samples.push_back([v, v]);
            }
            audio.0.push(Track {
                rate,
                queue: Arc::new(Mutex::new(input)),
                stream: None,
                written: 0,
                file: NamedTempFile::new()?,
            });
        }
        audio.flush_elapsed(Duration::from_secs(1))?;
        for format in [Format::Mp3, Format::Wav, Format::Flac] {
            let file = dir.path().join(format!("test.{}", format.ext()));
            audio.export(&file, format, &crate::config::Config::default())?;
            let out = crate::engine::ffmpeg()?
                .args(["-v", "error", "-i"])
                .arg(file)
                .args(["-map", "0:a", "-ac", "1", "-f", "s16le", "pipe:1"])
                .output()?;
            assert!(out.status.success() && (95000..99000).contains(&out.stdout.len()));
            assert!(
                out.stdout
                    .chunks_exact(2)
                    .any(|b| i16::from_le_bytes([b[0], b[1]]) > 2000)
            );
        }
        let mp3 = dir.path().join("custom.mp3");
        let config = crate::config::Config {
            rate: 1,
            bitrate: 3,
            ..Default::default()
        };
        audio.export(&mp3, Format::Mp3, &config)?;
        let probe = std::process::Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=sample_rate,bit_rate",
                "-of",
                "csv=p=0",
            ])
            .arg(mp3)
            .output()?;
        assert_eq!(
            String::from_utf8_lossy(&probe.stdout).trim(),
            "44100,320000"
        );
        audio.mux(&path, 30)?;
        let out = crate::engine::ffmpeg()?
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", "0:a", "-ac", "1", "-f", "f32le", "pipe:1"])
            .output()?;
        assert!(out.status.success());
        let samples: Vec<_> = out
            .stdout
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        assert!((47500..49500).contains(&samples.len()));
        for hz in [440., 880.] {
            let power: f32 = samples
                .iter()
                .enumerate()
                .map(|(i, x)| x * (i as f32 * hz * std::f32::consts::TAU / 48000.).sin())
                .sum();
            assert!(power.abs() > 1000.);
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires Windows playback and microphone devices; discards all input"]
    fn check_devices() {
        let devices = inputs().unwrap();
        assert!(!devices.is_empty());
        for (name, device) in devices {
            println!("打开输入设备 {name}");
            assert!(
                inputs()
                    .unwrap()
                    .iter()
                    .any(|(_, d)| same_device(d, &device))
            );
            std::thread::spawn(move || {
                let test = Audio::open(false, Mic::Selected(device)).unwrap();
                assert_eq!(test.0.len(), 1);
                assert!(test.0[0].queue.lock().unwrap().samples.is_empty());
            })
            .join()
            .unwrap();
        }
        let a = Audio::open(true, Mic::Default).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        for t in a.0 {
            let q = t.queue.lock().unwrap();
            assert!(q.samples.is_empty() && q.error.is_none());
        }
    }
}
