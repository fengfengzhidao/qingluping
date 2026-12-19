use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::PathBuf,
    sync::{Arc, Mutex},
};
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    pub format: i32,
    pub rate: i32,
    pub bitrate: i32,
    pub keys: [String; 3],
    pub dir: PathBuf,
    pub next: u64,
    pub encoder: i32,
    pub quality: i32,
    pub fps: i32,
    pub resolution: i32,
    pub delay: i32,
    pub clicks: bool,
    pub combos: bool,
    pub key_style: i32,
    pub key_size: i32,
    pub key_duration: i32,
    pub key_rows: i32,
    pub camera: i32,
    pub cam_size: i32,
    pub to_tray: bool,
    pub auto_hide: bool,
    pub naming: String,
    pub echo_cancel: bool,
    pub noise_suppression: bool,
    pub auto_gain: bool,
    pub volumes: [u16; 2],
    pub updates: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            keys: ["F2".into(), "F3".into(), "F4".into()],
            dir: PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
                .join("Videos")
                .join("轻录屏"),
            next: 1,
            encoder: 0,
            quality: 0,
            fps: 0,
            resolution: 0,
            delay: 0,
            clicks: false,
            combos: false,
            key_style: 0,
            key_size: 0,
            key_duration: 0,
            key_rows: 0,
            camera: 0,
            cam_size: 0,
            to_tray: true,
            auto_hide: true,
            naming: "{类型}_{编号}".into(),
            echo_cancel: true,
            noise_suppression: true,
            auto_gain: false,
            volumes: [100, 100],
            updates: true,
            format: 0,
            rate: 0,
            bitrate: 1,
        }
    }
}
#[derive(Clone)]
pub struct Store {
    file: PathBuf,
    config: Arc<Mutex<Config>>,
}
impl Store {
    pub fn open() -> io::Result<Self> {
        let file = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(io::ErrorKind::NotFound)?)
            .join("QingLuPing/settings.json");
        Self::load(file, Config::default())
    }
    fn load(file: PathBuf, default: Config) -> io::Result<Self> {
        let config = match fs::read(&file) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => default,
            Err(e) => return Err(e),
        };
        Ok(Self {
            file,
            config: Arc::new(Mutex::new(config)),
        })
    }
    pub fn get(&self) -> Config {
        self.config.lock().unwrap().clone()
    }
    pub fn save(&self, c: Config) -> io::Result<()> {
        let parent = self.file.parent().unwrap();
        fs::create_dir_all(parent)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer_pretty(&mut tmp, &c)?;
        tmp.persist(&self.file)?;
        *self.config.lock().unwrap() = c;
        Ok(())
    }
    pub fn folder(&self) -> io::Result<PathBuf> {
        let dir = self.get().dir;
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }
    // A single recording worker allocates names for both video and in-session screenshots.
    pub fn allocate(&self, ext: &str) -> io::Result<PathBuf> {
        let mut c = self.get();
        let dir = self.folder()?;
        let kind = match ext {
            "png" => "截图",
            "mp4" => "录制",
            _ => "音频",
        };
        loop {
            let name = filename(&c.naming, kind, c.next).map_err(io::Error::other)?;
            let path = dir.join(format!("{name}.{ext}"));
            c.next = c
                .next
                .checked_add(1)
                .ok_or_else(|| io::Error::other("请重新设置起始编号"))?;
            if !path.try_exists()? && !path.with_extension(format!("{ext}.qlp")).try_exists()? {
                self.save(c)?;
                return Ok(path);
            }
        }
    }
    #[cfg(test)]
    pub fn test(dir: PathBuf) -> Self {
        Self::load(
            dir.join("test.json"),
            Config {
                dir,
                ..Default::default()
            },
        )
        .unwrap()
    }
}
#[test]
fn numbering() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().to_owned();
    let store = Store::test(dir.clone());
    let mut c = store.get();
    c.next = 27;
    c.keys[0] = "Ctrl+Shift+F".into();
    store.save(c)?;
    fs::write(dir.join("录制_0027.mp4"), "old")?;
    assert_eq!(store.allocate("mp4")?, dir.join("录制_0028.mp4"));
    let loaded = Store::test(dir.clone());
    assert_eq!(loaded.get().keys[0], "Ctrl+Shift+F");
    assert_eq!(loaded.allocate("png")?, dir.join("截图_0029.png"));
    assert_eq!(loaded.allocate("mp3")?, dir.join("音频_0030.mp3"));
    assert_eq!(fs::read(dir.join("录制_0027.mp4"))?, b"old");
    Ok(())
}

impl Config {
    pub fn frames(&self) -> u64 {
        match self.fps {
            1 => 60,
            2 => 24,
            3 => 15,
            _ => 30,
        }
    }
    pub fn seconds(&self) -> u64 {
        match self.delay {
            1 => 3,
            2 => 5,
            3 => 10,
            _ => 0,
        }
    }
    pub fn sample_rate(&self) -> u32 {
        match self.rate {
            1 => 44100,
            2 => 32000,
            _ => 48000,
        }
    }
    pub fn kbps(&self) -> u32 {
        match self.bitrate {
            0 => 128,
            2 => 256,
            3 => 320,
            _ => 192,
        }
    }
}
#[test]
fn previous_settings() {
    let c: Config = serde_json::from_str(r#"{"next":37,"encoder":2}"#).unwrap();
    assert!(c.echo_cancel && c.noise_suppression && !c.auto_gain);
    assert_eq!(
        c,
        Config {
            next: 37,
            encoder: 2,
            ..Default::default()
        }
    );
    assert_eq!(
        (c.next, c.encoder, c.sample_rate(), c.kbps()),
        (37, 2, 48000, 192)
    );
}

pub fn filename(template: &str, kind: &str, number: u64) -> Result<String, &'static str> {
    let template = template.trim();
    if template.is_empty() || template.encode_utf16().count() > 100 {
        return Err("命名模板请填写 1～100 个字符");
    }
    if template
        .chars()
        .any(|c| c.is_control() || r#"<>:"/\|?*%"#.contains(c))
    {
        return Err("命名模板包含无效文件名字符或百分号");
    }
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
    let mut name = template
        .replace("{类型}", kind)
        .replace(
            "{日期}",
            &format!("{:04}-{:02}-{:02}", now.wYear, now.wMonth, now.wDay),
        )
        .replace(
            "{时间}",
            &format!("{:02}{:02}{:02}", now.wHour, now.wMinute, now.wSecond),
        )
        .replace("{编号}", &format!("{number:04}"));
    if name.contains(['{', '}']) {
        return Err("仅支持 {类型}、{日期}、{时间}、{编号}");
    }
    if !template.contains("{编号}") {
        name.push_str(&format!("_{number:04}"));
    }
    let stem = name
        .split('.')
        .next()
        .unwrap()
        .trim_end()
        .to_ascii_uppercase();
    if name.ends_with([' ', '.'])
        || name.encode_utf16().count() > 240
        || matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|n| n.chars().count() == 1 && "0123456789¹²³".contains(n))
    {
        return Err("文件名过长、为系统保留名称或以句点结尾");
    }
    Ok(name)
}

#[test]
fn custom_names() -> io::Result<()> {
    for bad in [
        "",
        "../test",
        "C:\\例子",
        "{未知}",
        "nul.txt",
        "{编号}.",
        "a%04d",
    ] {
        assert!(filename(bad, "录制", 1).is_err());
    }
    assert_eq!(
        filename("会议 {日期}_{时间}", "录制", 7)
            .unwrap()
            .chars()
            .count(),
        25
    );
    let tmp = tempfile::tempdir()?;
    let store = Store::test(tmp.path().into());
    let mut c = store.get();
    c.naming = "课程 {类型}-{编号}".into();
    c.volumes = [40, 85];
    c.auto_hide = false;
    store.save(c.clone())?;
    assert_eq!(Store::test(tmp.path().into()).get(), c);
    std::fs::create_dir(tmp.path().join("课程 录制-0001.mp4.qlp"))?;
    assert_eq!(
        store.allocate("mp4")?,
        tmp.path().join("课程 录制-0002.mp4")
    );
    assert_eq!(
        store.allocate("png")?,
        tmp.path().join("课程 截图-0003.png")
    );
    assert_eq!(
        store.allocate("wav")?,
        tmp.path().join("课程 音频-0004.wav")
    );
    Ok(())
}
