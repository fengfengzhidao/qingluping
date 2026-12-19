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
    peak: u16,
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

enum Pcm {
    Temp(NamedTempFile),
    Saved(std::fs::File, std::path::PathBuf),
}
impl Pcm {
    fn path(&self) -> &Path {
        match self {
            Self::Temp(f) => f.path(),
            Self::Saved(_, path) => path,
        }
    }
    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        match self {
            Self::Temp(f) => f.write_all(buf),
            Self::Saved(f, _) => f.write_all(buf),
        }
    }
}

struct Track {
    system: bool,
    queue: Arc<Mutex<Input>>,
    stream: Option<Stream>,
    rate: u64,
    file: Pcm,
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
                            q.peak = q.peak.max(l.unsigned_abs()).max(r.unsigned_abs());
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
            system,
            rate,
            file: Pcm::Temp(NamedTempFile::new()?),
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

pub struct Cache(std::path::PathBuf);
impl Cache {
    pub fn complete(self) {
        for name in ["tracks.json", "0.pcm", "1.pcm"] {
            let _ = std::fs::remove_file(self.0.join(name));
        }
        let _ = std::fs::remove_dir(self.0);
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
            q.peak = 0;
            if on {
                q.samples.clear();
                q.epoch = Some(std::time::Instant::now());
                q.consumed = 0;
            }
        }
    }
    pub fn protect(&mut self, path: &Path) -> io::Result<Cache> {
        let mut cache_path = path.as_os_str().to_owned();
        cache_path.push(".qlp");
        let cache = std::path::PathBuf::from(cache_path);
        std::fs::create_dir(&cache)?;
        let rates: Vec<_> = self.0.iter().map(|t| t.rate).collect();
        std::fs::write(cache.join("tracks.json"), serde_json::to_vec(&rates)?)?;
        for (i, t) in self.0.iter_mut().enumerate() {
            let p = cache.join(format!("{i}.pcm"));
            t.file = Pcm::Saved(std::fs::File::create_new(&p)?, p);
        }
        Ok(Cache(cache))
    }
    pub fn levels(&self, tx: &Sender<Event>) {
        if self.0.is_empty() {
            return;
        }
        let mut levels = [0f32; 2];
        for t in &self.0 {
            let peak = std::mem::take(&mut t.queue.lock().unwrap().peak);
            levels[usize::from(!t.system)] = (peak as f32 / 32768.).sqrt();
        }
        let _ = tx.send(Event::Levels(levels[0], levels[1]));
    }
    pub fn tick(&mut self, frames: u64, fps: u64) -> io::Result<()> {
        for t in &mut self.0 {
            t.flush_to(frames * t.rate / fps)?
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
    pub fn mux(mut self, video: &Path, frames: u64, fps: u64) -> Result<()> {
        if self.0.is_empty() {
            return Ok(());
        }
        self.active(false);
        for t in &mut self.0 {
            t.stream.take();
        }
        self.tick(frames, fps)?;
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
    let extension = format.ext();
    let path = store.allocate(extension)?;
    let cache = audio.protect(&path)?;
    let elapsed = audio.capture(rx, &tx)?;
    for track in &mut audio.0 {
        track.stream.take();
    }
    if elapsed.is_zero() {
        drop(audio);
        cache.complete();
        return Ok(());
    }
    let output = temp.path().join(format!("audio.{extension}"));
    audio.export(&output, format, &store.get())?;
    if path.try_exists()? {
        return Err("保存时文件名已被占用".into());
    }
    std::fs::rename(output, &path)?;
    drop(audio);
    cache.complete();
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
        let mut meter = Instant::now();
        self.active(true);
        loop {
            let action = rx.recv_timeout(Duration::from_millis(30));
            let now = Instant::now();
            if !paused {
                elapsed += now - last;
                if meter.elapsed() >= Duration::from_millis(80) {
                    self.levels(tx);
                    meter = now;
                }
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

// Only fixed filenames beneath an application-created cache may become FFmpeg inputs.
fn restore_one(cache: &Path, store: &crate::config::Store, audio_only: bool) -> Result<()> {
    let original = cache.with_extension("");
    let video =
        !audio_only && original.extension().is_some_and(|e| e == "mp4") && original.is_file();
    let marker = cache.join("tracks.json");
    if marker.metadata()?.len() > 128 {
        return Err("恢复信息无效".into());
    }
    let rates: Vec<u64> = serde_json::from_slice(&std::fs::read(&marker)?)?;
    if rates.len() > 2 || rates.iter().any(|&r| !(8000..=384000).contains(&r)) {
        return Err("恢复采样率无效".into());
    }
    let mut cmd = crate::engine::ffmpeg()?;
    cmd.stdin(Stdio::null())
        .stderr(Stdio::piped())
        .args(["-v", "error", "-n"]);
    if video {
        cmd.args(["-f", "mov", "-i"]).arg(&original);
    }
    let mut tracks = 0;
    for (i, rate) in rates.iter().enumerate() {
        let path = cache.join(format!("{i}.pcm"));
        if path.metadata().is_ok_and(|m| m.len() >= 4) {
            cmd.args(["-f", "s16le", "-ac", "2", "-ar", &rate.to_string(), "-i"])
                .arg(path);
            tracks += 1;
        }
    }
    if !video && tracks == 0 {
        return Err("没有可用片段".into());
    }
    if video {
        cmd.args(["-map", "0:v:0", "-c:v", "copy"]);
    }
    let first = usize::from(video);
    if tracks == 2 {
        cmd.args([
            "-filter_complex",
            &format!(
                "[{first}:a][{}:a]amix=inputs=2:duration=longest[a]",
                first + 1
            ),
            "-map",
            "[a]",
        ]);
    } else if tracks == 1 {
        cmd.args(["-map", &format!("{first}:a")]);
    }
    if tracks > 0 {
        if video {
            cmd.args(["-c:a", "aac", "-ar", "48000", "-b:a", "192k"]);
        } else {
            cmd.args(["-c:a", "flac"]);
        }
    }
    let ext = if video { "mp4" } else { "flac" };
    let temp = tempfile::tempdir_in(store.folder()?)?;
    let out = temp.path().join(format!("recovered.{ext}"));
    if let Err(err) = crate::engine::finish(
        cmd.args(["-abort_on", "empty_output_stream"])
            .arg(&out)
            .spawn()?,
    ) {
        // A crash before the first complete video fragment can still leave useful PCM.
        if video && tracks > 0 {
            return restore_one(cache, store, true);
        }
        return Err(err);
    }
    let path = store.allocate(ext)?;
    if path.try_exists()? {
        return Err("文件已存在".into());
    }
    std::fs::rename(out, path)?;
    std::fs::rename(&marker, cache.join("recovered.json"))?;
    Ok(())
}

fn is_pending(e: &std::fs::DirEntry) -> bool {
    let p = e.path();
    e.file_type().is_ok_and(|t| t.is_dir())
        && p.extension().is_some_and(|s| s == "qlp")
        && p.join("tracks.json").is_file()
}
pub fn has_pending(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|mut items| items.any(|e| e.is_ok_and(|e| is_pending(&e))))
}

pub fn recover(store: crate::config::Store, tx: Sender<Event>) -> Result<()> {
    let mut ok = 0;
    let mut failed = 0;
    for entry in std::fs::read_dir(store.folder()?)? {
        let e = entry?;
        let p = e.path();
        if !is_pending(&e) {
            continue;
        }
        if restore_one(&p, &store, false).is_ok() {
            ok += 1
        } else {
            failed += 1
        }
    }
    let msg = if ok + failed == 0 {
        "没有待恢复的录制".into()
    } else {
        format!("已另存 {ok} 项，失败 {failed} 项，原始文件保留在保存目录")
    };
    tx.send(Event::Notice(msg)).ok();
    Ok(())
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
            system: false,
            rate: 48000,
            file: Pcm::Temp(NamedTempFile::new()?),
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
    fn interrupted_audio_and_levels() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = crate::config::Store::test(tmp.path().to_owned());
        let mut audio = Audio::default();
        for system in [true, false] {
            let mut q = Input::default();
            q.peak = if system { 8192 } else { 32768 };
            q.samples.resize(4800, [1234, 2345]);
            audio.0.push(Track {
                queue: Arc::new(Mutex::new(q)),
                stream: None,
                rate: 48000,
                system,
                file: Pcm::Temp(NamedTempFile::new()?),
                written: 0,
            });
        }
        let (tx, rx) = std::sync::mpsc::channel();
        audio.levels(&tx);
        assert!(matches!(rx.recv()?, Event::Levels(0.5, 1.0)));
        let path = store.allocate("mp3")?;
        let _cache = audio.protect(&path)?;
        audio.tick(6, 60)?;
        assert_eq!(audio.0[0].written, 4800);
        drop(audio);
        assert!(has_pending(tmp.path()));
        recover(store.clone(), tx.clone())?;
        assert!(!has_pending(tmp.path()));
        let saved = tmp.path().join("音频_0002.flac");
        assert!(saved.metadata()?.len() > 0);
        recover(store.clone(), tx)?;
        assert_eq!(store.get().next, 3);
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
                system: false,
                written: 0,
                file: Pcm::Temp(NamedTempFile::new()?),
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
        audio.mux(&path, 30, 30)?;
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
