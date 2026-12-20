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
    volume: u16,
}
fn gain(sample: i16, volume: u16) -> i16 {
    (sample as i32 * volume.min(150) as i32 / 100).clamp(i16::MIN as i32, i16::MAX as i32) as i16
}

fn capture_stream(
    system: bool,
    device: cpal::Device,
    queue: Arc<Mutex<Input>>,
    recording: bool,
) -> Result<(Stream, u64)> {
    let config = if system {
        device.default_output_config()?
    } else {
        device.default_input_config()?
    };
    let rate = config.sample_rate().0 as u64;
    let channels = config.channels() as usize;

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
            if recording && gap > rate / 40 {
                let len = q.samples.len() + gap.min(rate) as usize;
                q.samples.resize(len, [0, 0]);
            }
            macro_rules! collect {
                ($ty:ty) => {{
                    for frame in buf.as_slice::<$ty>().unwrap().chunks_exact(channels) {
                        let l = frame[0].to_sample::<i16>();
                        let r = frame.get(1).map_or(l, |v| v.to_sample::<i16>());
                        if recording {
                            q.samples.push_back([l, r]);
                        } else {
                            q.peak = q.peak.max(l.unsigned_abs()).max(r.unsigned_abs());
                        }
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
    Ok((stream, rate))
}

// Disconnecting the sender releases WASAPI on its worker thread.
pub struct Meter {
    queue: Arc<Mutex<Input>>,
    _stop: Sender<()>,
}
impl Meter {
    pub fn start(system: bool, device: Option<cpal::Device>) -> Self {
        let queue = Arc::new(Mutex::new(Input::default()));
        let data = queue.clone();
        let (stop, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let open = || -> Result<Stream> {
                keep_com_alive()?;
                let host = cpal::default_host();
                let device = if system {
                    host.default_output_device()
                } else {
                    device.or_else(|| host.default_input_device())
                }
                .ok_or("未找到设备")?;
                let (stream, _) = capture_stream(system, device, data.clone(), false)?;
                let mut q = data.lock().unwrap();
                q.epoch = Some(Instant::now());
                q.active = true;
                Ok(stream)
            };
            match open() {
                Ok(_stream) => {
                    let _ = rx.recv();
                }
                Err(e) => data.lock().unwrap().error = Some(e.to_string()),
            }
        });
        Self { queue, _stop: stop }
    }
    pub fn read(&self, volume: u16) -> (f32, &'static str) {
        let mut q = self.queue.lock().unwrap();
        if q.error.is_some() {
            return (0., "设备不可用");
        }
        if !q.active {
            return (0., "连接中");
        }
        let peak = std::mem::take(&mut q.peak) as f32 * volume as f32 / 3276800.;
        (
            peak.min(1.).sqrt(),
            if volume == 0 {
                "已静音"
            } else if peak >= 1. {
                "音量过高"
            } else {
                "实时电平"
            },
        )
    }
}
impl Track {
    fn open(system: bool, device: cpal::Device, volume: u16) -> Result<Self> {
        let queue = Arc::new(Mutex::new(Input::default()));
        let (stream, rate) = capture_stream(system, device, queue.clone(), true)?;
        Ok(Self {
            queue,
            stream: Some(stream),
            system,
            rate,
            file: Pcm::Temp(NamedTempFile::new()?),
            written: 0,
            volume,
        })
    }

    // Use video frame count as the clock. WASAPI loopback sends no packets during silence.
    fn take(&self, count: usize) -> io::Result<Vec<[i16; 2]>> {
        let mut q = self.queue.lock().unwrap();
        if let Some(err) = q.error.take() {
            return Err(io::Error::other(err));
        }
        let available = count.min(q.samples.len());
        let mut block: Vec<_> = q.samples.drain(..available).collect();
        q.consumed += count as u64;
        drop(q);
        block.resize(count, [0; 2]);
        Ok(block)
    }
    fn write(&mut self, block: &[[i16; 2]]) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(block.len() * 4);
        let mut peak = 0;
        for sample in block.iter().flatten() {
            let v = gain(*sample, self.volume);
            peak = peak.max(v.unsigned_abs());
            bytes.extend(v.to_le_bytes());
        }
        self.file.write_all(&bytes)?;
        self.written += block.len() as u64;
        let mut q = self.queue.lock().unwrap();
        q.peak = q.peak.max(peak);
        Ok(())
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
pub struct Audio(Vec<Track>, Option<Box<Voice>>);

struct Voice {
    apm: sonora::AudioProcessing,
    reference: Option<Vec<f32>>,
    capture: Vec<f32>,
    output: Vec<f32>,
    elapsed: Duration,
}

fn recording_aec() -> sonora::config::EchoCanceller3Config {
    let mut aec = sonora::config::EchoCanceller3Config::default();
    let s = &mut aec.suppressor;

    // Detect the speaker over music after 4 qualifying 4 ms blocks instead of 12.
    let detector = &mut s.dominant_nearend_detection;
    detector.enr_threshold = 0.5;
    detector.snr_threshold = 15.0;
    detector.trigger_threshold = 4;
    detector.hold_duration = 55;

    // During speech, widen the transition to full suppression, especially for
    // consonants. Keep the normal masks and the adaptive delay estimator.
    let speech = &mut s.nearend_tuning;
    speech.mask_lf.enr_transparent = 1.3;
    speech.mask_lf.enr_suppress = 2.5;
    speech.mask_hf.enr_transparent = 0.4;
    speech.mask_hf.enr_suppress = 1.4;
    speech.max_inc_factor = 4.0;
    speech.max_dec_factor_lf = 0.55;
    // Let deeply suppressed bands reopen quickly at the start of a word.
    // This controls the first gain increase, not the minimum output gain.
    s.floor_first_increase = 0.05;
    aec
}

impl Voice {
    fn new(cfg: &crate::config::Config, system: Option<u64>, mic: u64) -> Option<Box<Self>> {
        let reference = system.filter(|_| cfg.echo_cancel);
        if reference.is_none() && !cfg.noise_suppression && !cfg.auto_gain {
            return None;
        }
        let capture = sonora::StreamConfig::new(mic as u32, 1);
        let render = sonora::StreamConfig::new(reference.unwrap_or(mic) as u32, 1);
        let mut builder = sonora::AudioProcessing::builder();
        if reference.is_some() {
            builder = builder.echo_canceller3_config(recording_aec());
        }
        let apm = builder
            .config(sonora::Config {
                echo_canceller: reference.map(|_| sonora::config::EchoCanceller {
                    // Ease suppression when playback does not reach the microphone.
                    transparent_mode: sonora::config::TransparentModeType::Hmm,
                    ..Default::default()
                }),
                noise_suppression: cfg.noise_suppression.then(Default::default),
                gain_controller2: cfg.auto_gain.then(|| sonora::config::GainController2 {
                    adaptive_digital: Some(Default::default()),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .capture_config(capture)
            .render_config(render)
            .build();
        Some(Box::new(Self {
            apm,
            reference: reference.map(|_| vec![0.; render.num_frames()]),
            capture: vec![0.; capture.num_frames()],
            output: vec![0.; capture.num_frames().max(render.num_frames())],
            elapsed: Duration::ZERO,
        }))
    }
    // One 10 ms block per stream. Only a final partial block needs zero padding.
    fn process(&mut self, system: &[[i16; 2]], mic: &mut [[i16; 2]]) -> io::Result<()> {
        fn mono(src: &[[i16; 2]], dst: &mut [f32]) {
            dst.fill(0.);
            for ([l, r], out) in src.iter().zip(dst) {
                *out = (*l as f32 + *r as f32) / 65536.;
            }
        }
        if let Some(reference) = &mut self.reference {
            mono(system, reference);
            self.apm
                .process_render_f32(&[reference], &mut [&mut self.output[..reference.len()]])
                .map_err(|e| io::Error::other(format!("回声参考处理失败 ({e})")))?;
        }
        mono(mic, &mut self.capture);
        self.apm
            .process_capture_f32(
                &[&self.capture],
                &mut [&mut self.output[..self.capture.len()]],
            )
            .map_err(|e| io::Error::other(format!("麦克风处理失败 ({e})")))?;
        // At e.g. 22050 Hz alternate blocks have one extra sample.
        for (i, pair) in mic.iter_mut().enumerate() {
            let v = self.output[i.min(self.capture.len() - 1)];
            *pair = [(v * 32768.).round() as i16; 2];
        }
        Ok(())
    }
}

// Share the same mix for video, audio-only exports and interrupted recordings.
fn map_audio(cmd: &mut std::process::Command, first: usize, tracks: usize, rate: u32) {
    if tracks == 2 {
        // Limit after resampling. Keep unity gain below -1 dBFS, disable automatic
        // make-up gain and compensate the limiter's 5 ms lookahead for A/V sync.
        let filter = format!(
            "[{first}:a][{}:a]amix=inputs=2:duration=longest:normalize=0,\
             aresample={rate},alimiter=limit=0.891251:attack=5:release=80:level=0:latency=1[a]",
            first + 1
        );
        cmd.args(["-filter_complex", &filter, "-map", "[a]"]);
    } else if tracks == 1 {
        cmd.args(["-map", &format!("{first}:a")]);
    }
}

impl Audio {
    pub fn open(system: bool, mic: Mic, cfg: &crate::config::Config) -> Result<Self> {
        keep_com_alive()?;
        let host = cpal::default_host();
        let mut tracks = Vec::new();
        if system {
            let device = host.default_output_device().ok_or("没有默认播放设备")?;
            tracks.push(
                Track::open(true, device, cfg.volumes[0])
                    .map_err(|e| format!("系统声音不可用 ({e})"))?,
            );
        }
        let device = match mic {
            Mic::Off => None,
            Mic::Default => Some(host.default_input_device().ok_or("没有默认麦克风")?),
            Mic::Selected(device) => Some(device),
        };
        if let Some(device) = device {
            tracks.push(
                Track::open(false, device, cfg.volumes[1])
                    .map_err(|e| format!("麦克风不可用，请刷新并重新选择 ({e})"))?,
            );
        }
        let voice = tracks.last().filter(|t| !t.system).and_then(|mic| {
            Voice::new(
                cfg,
                tracks.first().filter(|t| t.system).map(|t| t.rate),
                mic.rate,
            )
        });
        Ok(Self(tracks, voice))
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
        self.flush_elapsed(Duration::from_nanos(
            (frames as u128 * 1_000_000_000).div_ceil(fps as u128) as u64,
        ))
    }
    fn add_inputs(&self, cmd: &mut std::process::Command, first: usize, rate: u32) {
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
        map_audio(cmd, first, self.0.len(), rate);
    }
    fn flush_elapsed(&mut self, elapsed: Duration) -> io::Result<()> {
        let remaining = |t: &Track, end: Duration| {
            ((end.as_nanos() * t.rate as u128 / 1_000_000_000) as u64).saturating_sub(t.written)
                as usize
        };
        let Some(voice) = &mut self.1 else {
            for track in &mut self.0 {
                let block = track.take(remaining(track, elapsed))?;
                track.write(&block)?;
            }
            return Ok(());
        };
        let (mic, other) = self.0.split_last_mut().unwrap();
        let active = mic.queue.lock().unwrap().active;
        // Both devices use the same recording clock, even at different sample rates.
        while voice.elapsed < elapsed {
            let next = voice.elapsed + Duration::from_millis(10);
            if active && next > elapsed {
                break;
            }
            let end = next.min(elapsed);
            let reference = if let Some(system) = other.first_mut() {
                let samples = system.take(remaining(system, end))?;
                system.write(&samples)?;
                samples
            } else {
                Vec::new()
            };
            let mut samples = mic.take(remaining(mic, end))?;
            voice.process(&reference, &mut samples)?;
            mic.write(&samples)?;
            voice.elapsed = end;
        }
        Ok(())
    }
    fn export(&self, path: &Path, format: Format, settings: &crate::config::Config) -> Result<()> {
        let mut cmd = crate::engine::ffmpeg()?;
        cmd.stdin(Stdio::null()).args(["-v", "error", "-n"]);
        self.add_inputs(&mut cmd, 0, settings.sample_rate());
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
        self.add_inputs(&mut cmd, 1, 48000);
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
    let mut audio = Audio::open(system, mic, &store.get())?;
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
    let mix_rate = if video {
        48000
    } else {
        rates.first().copied().unwrap_or(48000) as u32
    };
    map_audio(&mut cmd, usize::from(video), tracks, mix_rate);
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
    fn speaker_echo() -> Result<()> {
        let cfg = crate::config::Config {
            noise_suppression: false,
            ..Default::default()
        };
        assert!(Voice::new(&cfg, None, 48000).is_none());
        let mut voice = Voice::new(&cfg, Some(48000), 48000).unwrap();
        let mut seed = 17u32;
        let mut delay = VecDeque::from(vec![0i16; 8352]); // 174 ms
        let mut energy = [0f64; 2];
        let mut signal = 0i32;
        let mut near_power = 0.;
        for frame in 0..500 {
            let mut play = [[0; 2]; 480];
            let mut mic = play;
            for (speaker, input) in play.iter_mut().zip(&mut mic) {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                signal = (signal * 3 + (seed as i32 >> 16)) / 4;
                *speaker = [signal as i16; 2];
                delay.push_back(speaker[0] / 2);
                *input = [delay.pop_front().unwrap(); 2];
                if (250..400).contains(&frame) {
                    energy[0] += (input[0] as f64).powi(2);
                }
            }
            // A separate near-end tone must survive while the loudspeaker is active.
            if frame >= 400 {
                for (i, pair) in mic.iter_mut().enumerate() {
                    *pair = [pair[0].saturating_add(
                        (8000. * (std::f64::consts::TAU * i as f64 / 80.).sin()) as i16,
                    ); 2];
                }
            }
            voice.process(&play, &mut mic)?;
            if frame >= 450 {
                let mut bins = [0.; 2];
                for (i, p) in mic.iter().enumerate() {
                    let (sin, cos) = (std::f64::consts::TAU * i as f64 / 80.).sin_cos();
                    bins[0] += sin * p[0] as f64;
                    bins[1] += cos * p[0] as f64;
                }
                near_power += bins[0].hypot(bins[1]) / 240.;
            }
            if (250..400).contains(&frame) {
                energy[1] += mic.iter().map(|p| (p[0] as f64).powi(2)).sum::<f64>();
            }
        }
        let reduction = 10. * (energy[0] / energy[1].max(1.)).log10();
        println!("模拟外放回声衰减 {reduction:.1} dB");
        println!("近端测试音幅值 {:.0} / 8000", near_power / 50.);
        assert!(near_power / 50. > 3000.);
        assert!(reduction > 10.);
        Ok(())
    }

    #[test]
    fn speech_survives_unrelated_playback() -> Result<()> {
        assert!(recording_aec().validate());
        let cfg = crate::config::Config {
            noise_suppression: false,
            ..Default::default()
        };
        let mut voice = Voice::new(&cfg, Some(48000), 48000).unwrap();
        let mut tones = [0.0; 3];
        let mut blocks = 0;
        // A headset-like case: loud playback, with only a quiet voice-like
        // signal on the mic. Check several harmonics after initial adaptation.
        for frame in 0..400 {
            let mut play = [[0; 2]; 480];
            let mut mic = play;
            for i in 0..480 {
                let wave = |hz: f64| (std::f64::consts::TAU * i as f64 * hz / 48000.).sin();
                play[i] =
                    [(6000. * wave(300.) + 5000. * wave(700.) + 3000. * wave(2700.)) as i16; 2];
                if frame >= 45 && frame % 40 < 20 {
                    mic[i] =
                        [(1600. * wave(200.) + 1200. * wave(600.) + 600. * wave(2600.)) as i16; 2];
                }
            }
            voice.process(&play, &mut mic)?;
            if frame >= 240 && (4..18).contains(&(frame % 40)) {
                for (total, hz) in tones.iter_mut().zip([200., 600., 2600.]) {
                    let (mut sin, mut cos) = (0.0_f64, 0.0_f64);
                    for (i, pair) in mic.iter().enumerate() {
                        let (s, c) = (std::f64::consts::TAU * i as f64 * hz / 48000.).sin_cos();
                        sin += pair[0] as f64 * s;
                        cos += pair[0] as f64 * c;
                    }
                    *total += sin.hypot(cos) / 240.;
                }
                blocks += 1;
            }
        }
        for (total, input) in tones.into_iter().zip([1600., 1200., 600.]) {
            assert!(total / blocks as f64 > input * 0.65);
        }
        Ok(())
    }

    #[test]
    fn mic_only_filters() -> Result<()> {
        for ns in [true, false] {
            let cfg = crate::config::Config {
                noise_suppression: ns,
                auto_gain: !ns,
                ..Default::default()
            };
            let mut voice = Voice::new(&cfg, None, 48000).unwrap();
            assert!(voice.reference.is_none());
            let mut seed = 93u32;
            let mut power = [0f64; 2];
            for i in 0..130 {
                let mut mic = [[0; 2]; 480];
                for (j, p) in mic.iter_mut().enumerate() {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    *p = [if ns {
                        (seed as i32 >> 21) as i16
                    } else {
                        (500. * (j as f64 * std::f64::consts::TAU / 80.).sin()) as i16
                    }; 2];
                    if i >= 100 {
                        power[0] += (p[0] as f64).powi(2);
                    }
                }
                voice.process(&[], &mut mic)?;
                if i >= 100 {
                    power[1] += mic.iter().map(|p| (p[0] as f64).powi(2)).sum::<f64>();
                }
            }
            if ns {
                assert!(power[1] < power[0] * 0.6);
            } else {
                assert!(power[1] > power[0] * 1.1);
            }
        }
        Ok(())
    }

    #[test]
    fn voice_blocks() -> Result<()> {
        let cfg = crate::config::Config {
            auto_gain: true,
            ..Default::default()
        };
        for (system, mic) in [
            (44100, 48000),
            (48000, 44100),
            (48000, 16000),
            (96000, 48000),
        ] {
            let mut audio = Audio(Vec::new(), Voice::new(&cfg, Some(system), mic));
            for (system, rate) in [(true, system), (false, mic)] {
                audio.0.push(Track {
                    system,
                    rate,
                    stream: None,
                    queue: Default::default(),
                    file: Pcm::Temp(NamedTempFile::new()?),
                    written: 0,
                    volume: 100,
                });
            }
            audio.active(true);
            for t in &audio.0 {
                t.queue.lock().unwrap().samples.resize(10000, [1234, -456]);
            }
            audio.tick(1, 30)?;
            audio.active(false);
            audio.tick(1, 30)?;
            audio.active(true);
            audio.tick(2, 30)?;
            audio.active(false);
            audio.tick(2, 30)?;
            for t in &audio.0 {
                assert_eq!(t.written, t.rate * 2 / 30);
            }
            let raw = std::fs::read(audio.0[0].file.path())?;
            assert_eq!(&raw[..4], &[210, 4, 56, 254]);
        }
        Ok(())
    }

    #[test]
    fn audio_pause() -> Result<()> {
        use std::{sync::mpsc, thread};

        let queue = Arc::new(Mutex::new(Input::default()));
        let mut audio = Audio(
            vec![Track {
                queue: queue.clone(),
                stream: None,
                system: false,
                rate: 48000,
                file: Pcm::Temp(NamedTempFile::new()?),
                written: 0,
                volume: 100,
            }],
            None,
        );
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
                volume: 100,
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
        let recovered = decode_stereo(&saved)?;
        assert_eq!(recovered.len(), 4800);
        assert_eq!(recovered[2400], [2468, 4690]);
        recover(store.clone(), tx)?;
        assert_eq!(store.get().next, 3);
        Ok(())
    }

    fn decode_stereo(path: &Path) -> Result<Vec<[i16; 2]>> {
        let out = crate::engine::ffmpeg()?
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-ac", "2", "-f", "s16le", "pipe:1"])
            .output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(out
            .stdout
            .chunks_exact(4)
            .map(|b| {
                [
                    i16::from_le_bytes([b[0], b[1]]),
                    i16::from_le_bytes([b[2], b[3]]),
                ]
            })
            .collect())
    }

    #[test]
    fn mix_preserves_level_and_limits_peaks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut audio = Audio::default();
        for system in [true, false] {
            let mut track = Track {
                queue: Arc::new(Mutex::new(Input::default())),
                stream: None,
                rate: 48000,
                system,
                file: Pcm::Temp(NamedTempFile::new()?),
                written: 0,
                volume: 100,
            };
            let mut frames = vec![[0, 0]; 24000];
            if !system {
                frames[480] = [8000, -8000];
            }
            frames[2400..4800].fill([6000, -6000]);
            frames[9600..12000].fill([26000, -26000]);
            frames[21600..].fill([3000, -3000]);
            track.write(&frames)?;
            audio.0.push(track);
        }
        let path = dir.path().join("双录 峰值.wav");
        audio.export(&path, Format::Wav, &Default::default())?;
        let pcm = decode_stereo(&path)?;
        assert_eq!(pcm.len(), 24000);
        assert_eq!(pcm[480], [8000, -8000]);
        assert_eq!(pcm[3600], [12000, -12000]);
        assert!(pcm.iter().flatten().all(|s| s.unsigned_abs() <= 29206));
        assert!(pcm[11000][0] > 29000 && pcm[11000][1] < -29000);
        assert_eq!(pcm[23999], [6000, -6000]);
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
                volume: 100,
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
                let test = Audio::open(false, Mic::Selected(device), &Default::default()).unwrap();
                assert_eq!(test.0.len(), 1);
                assert!(test.0[0].queue.lock().unwrap().samples.is_empty());
            })
            .join()
            .unwrap();
        }
        let meters = [Meter::start(true, None), Meter::start(false, None)];
        for meter in &meters {
            for _ in 0..60 {
                if meter.read(100).1 != "连接中" {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(meter.read(0).1, "已静音");
            assert!(meter.queue.lock().unwrap().samples.is_empty());
        }
        drop(meters);
        let a = Audio::open(true, Mic::Default, &Default::default()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(150));
        for t in a.0 {
            let q = t.queue.lock().unwrap();
            assert!(q.samples.is_empty() && q.error.is_none());
        }
    }
}

#[test]
fn volume_limits() {
    assert_eq!(gain(i16::MIN, 100), i16::MIN);
    assert_eq!(gain(32000, 0), 0);
    assert_eq!(gain(-16000, 25), -4000);
    assert_eq!(gain(12000, 150), 18000);
    assert_eq!(gain(32000, 150), i16::MAX);
    assert_eq!(gain(-32000, 150), i16::MIN);
}
