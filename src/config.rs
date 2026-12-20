use crate::{
    hid::{COLS, Frame, ROWS},
    layout::KEYS,
    wide,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME,
    Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW},
    System::SystemInformation::GetSystemTime,
};

pub type Color = [u8; 3];
pub const ANIMATED_BASE: usize = 0;
pub const PALETTE_NAMES: &[&str] = &[
    "Animation tint",
    "Panels",
    "Dialog backdrop",
    "Keycaps",
    "Key labels",
    "Buttons",
    "Borders",
    "Accent",
    "Accent text",
    "Main text",
    "Secondary text",
    "Alerts",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundMode {
    Animated,
    Solid,
    #[default]
    Gradient,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Background {
    pub mode: BackgroundMode,
    pub solid: Color,
    pub gradient: [Color; 2],
}

impl Default for Background {
    fn default() -> Self {
        Self {
            mode: BackgroundMode::default(),
            solid: [13, 16, 20],
            gradient: [[185, 200, 238], [52, 50, 86]],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Theme {
    pub colors: [Color; 12],
    pub font: String,
}

pub struct ThemePreset {
    pub name: &'static str,
    colors: [Color; 6],
    accent_text: Color,
}

const PRESET_COLOR_SLOTS: [usize; 6] = [3, 1, 5, 7, 9, 10];

pub const THEME_PRESETS: [ThemePreset; 2] = [
    ThemePreset {
        name: "Midnight Indigo",
        colors: [
            [0x20, 0x28, 0x3C],
            [0x1C, 0x22, 0x34],
            [0x42, 0x4D, 0x6A],
            [0x85, 0x8F, 0xF2],
            [0xF1, 0xF4, 0xFF],
            [0xAB, 0xB5, 0xCE],
        ],
        accent_text: [0x20, 0x28, 0x3C],
    },
    FROSTED_PLATINUM,
];

const FROSTED_PLATINUM: ThemePreset = ThemePreset {
    name: "Frosted Platinum",
    colors: [
        [0xDE, 0xE4, 0xF0],
        [0xE9, 0xED, 0xF7],
        [0xC5, 0xCF, 0xE3],
        [0x4E, 0x5F, 0xB8],
        [0x22, 0x2A, 0x40],
        [0x4D, 0x59, 0x75],
    ],
    accent_text: [0xF1, 0xF4, 0xFF],
};

impl ThemePreset {
    pub fn matches(&self, theme: &Theme) -> bool {
        self.palette().all(|(slot, color)| theme.colors[slot] == color)
    }

    pub fn apply(&self, theme: &mut Theme) {
        for (slot, color) in self.palette() {
            theme.colors[slot] = color;
        }
        theme.colors[4] = theme.colors[9];
        theme.colors[8] = self.accent_text;
    }

    fn palette(&self) -> impl Iterator<Item = (usize, Color)> {
        PRESET_COLOR_SLOTS.into_iter().zip(self.colors)
    }
}

impl Default for Theme {
    fn default() -> Self {
        let mut theme = Self {
            colors: [
                [13, 16, 20],
                [20, 25, 32],
                [10, 17, 24],
                [20, 25, 32],
                [244, 247, 251],
                [23, 28, 35],
                [53, 61, 72],
                [75, 102, 184],
                [255, 255, 255],
                [244, 247, 251],
                [184, 192, 202],
                [255, 171, 146],
            ],
            font: "Inter".into(),
        };
        FROSTED_PLATINUM.apply(&mut theme);
        theme
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Binding {
    Website(String),
    Executable(String),
    File(String),
    Text(String),
}

impl Binding {
    pub fn value(&self) -> &str {
        match self {
            Self::Website(value)
            | Self::Executable(value)
            | Self::File(value)
            | Self::Text(value) => value,
        }
    }

    pub fn validate(&self) -> Result<(), &'static str> {
        let value = self.value();
        if value.is_empty() || value.contains('\0') || value.encode_utf16().count() > 8192 {
            return Err("Enter a value between 1 and 8192 characters.");
        }
        match self {
            Self::Text(_) => Ok(()),
            Self::Website(_) => {
                let address = value
                    .strip_prefix("https://")
                    .or_else(|| value.strip_prefix("http://"));
                if address.is_some_and(|address| {
                    address
                        .split(['/', '?', '#'])
                        .next()
                        .is_some_and(|host| !host.is_empty())
                        && !value
                            .contains(|c: char| c.is_whitespace() || c.is_control() || c == '\\')
                }) {
                    Ok(())
                } else {
                    Err("Enter a full http:// or https:// web address.")
                }
            }
            Self::Executable(_) | Self::File(_) => {
                let path = Path::new(value);
                if !path.is_absolute() || path.file_name().is_none() {
                    return Err("Choose an absolute file path.");
                }
                if matches!(self, Self::Executable(_))
                    && !path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                {
                    return Err("Choose a Windows .exe file.");
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Light {
    pub color: Color,
    pub brightness: u8,
}

impl Default for Light {
    fn default() -> Self {
        Self {
            color: [113, 222, 209],
            brightness: 100,
        }
    }
}

impl Light {
    pub fn effective(self, profile_brightness: u8) -> Color {
        let scale = self.brightness as u32 * profile_brightness as u32;
        self.color
            .map(|c| ((c as u32 * scale + 5000) / 10000) as u8)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hypershift {
    pub trigger: Option<u16>,
    pub brightness: Option<u8>,
    pub lights: BTreeMap<u16, Light>,
    pub bindings: BTreeMap<u16, Binding>,
}

impl Default for Hypershift {
    fn default() -> Self {
        Self {
            trigger: Some(0x11d),
            brightness: None,
            lights: BTreeMap::new(),
            bindings: BTreeMap::new(),
        }
    }
}

impl Hypershift {
    pub fn hold_key(&self) -> Option<u16> {
        self.trigger.filter(|_| {
            self.brightness.is_some() || !self.lights.is_empty() || !self.bindings.is_empty()
        })
    }
}

pub fn can_hold(scan: u16) -> bool {
    scan > 0 && scan < 0x200 && KEYS.iter().any(|key| key.scan == scan)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub brightness: u8,
    pub lights: BTreeMap<u16, Light>,
    pub bindings: BTreeMap<u16, Binding>,
    pub hypershift: Hypershift,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: "Default".into(),
            brightness: 100,
            lights: BTreeMap::new(),
            bindings: BTreeMap::new(),
            hypershift: Hypershift::default(),
        }
    }
}

impl Profile {
    pub fn lights_mut(&mut self, shifted: bool) -> &mut BTreeMap<u16, Light> {
        if shifted {
            &mut self.hypershift.lights
        } else {
            &mut self.lights
        }
    }

    pub fn bindings(&self, shifted: bool) -> &BTreeMap<u16, Binding> {
        if shifted {
            &self.hypershift.bindings
        } else {
            &self.bindings
        }
    }

    pub fn bindings_mut(&mut self, shifted: bool) -> &mut BTreeMap<u16, Binding> {
        if shifted {
            &mut self.hypershift.bindings
        } else {
            &mut self.bindings
        }
    }

    pub fn light(&self, led: u16, shifted: bool) -> Option<&Light> {
        shifted
            .then(|| self.hypershift.lights.get(&led))
            .flatten()
            .or_else(|| self.lights.get(&led))
    }

    pub fn brightness(&self, shifted: bool) -> u8 {
        if shifted {
            self.hypershift.brightness.unwrap_or(self.brightness)
        } else {
            self.brightness
        }
    }

    pub fn frame(&self, shifted: bool) -> Frame {
        let mut frame = Frame::default();
        for (row, entries) in frame.iter_mut().enumerate() {
            for (col, value) in entries.iter_mut().enumerate() {
                if let Some(light) = self.light((row * COLS + col) as u16, shifted) {
                    *value = light.effective(self.brightness(shifted));
                }
            }
        }
        frame
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Config {
    pub version: u32,
    pub active: usize,
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub theme: Theme,
    #[serde(default)]
    pub background: Background,
    #[serde(default)]
    pub backup_folder: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            active: 0,
            profiles: vec![Profile::default()],
            theme: Theme::default(),
            background: Background::default(),
            backup_folder: None,
        }
    }
}

impl Config {
    pub fn active(&self) -> &Profile {
        &self.profiles[self.active]
    }

    pub fn active_mut(&mut self) -> &mut Profile {
        &mut self.profiles[self.active]
    }

    pub fn with_unique_name(&self, name: &str) -> String {
        if self
            .profiles
            .iter()
            .all(|profile| !profile.name.eq_ignore_ascii_case(name))
        {
            return name.into();
        }
        let base: String = name.chars().take(65).collect();
        (2..)
            .map(|id| format!("{base} ({id})"))
            .find(|candidate| {
                self.profiles
                    .iter()
                    .all(|p| !p.name.eq_ignore_ascii_case(candidate))
            })
            .expect("bounded profile collection")
    }

    fn validate(&self) -> io::Result<()> {
        if self.version != 1
            || self.profiles.is_empty()
            || self.profiles.len() > 256
            || self.active >= self.profiles.len()
            || self.theme.font.trim().is_empty()
            || self.theme.font.encode_utf16().count() > 31
            || self.theme.font.contains('\0')
            || self
                .backup_folder
                .as_ref()
                .is_some_and(|p| !p.is_absolute())
        {
            return Err(invalid("Invalid or incompatible KeyWeft backup"));
        }
        for (index, p) in self.profiles.iter().enumerate() {
            if p.name.trim().is_empty()
                || p.name.chars().count() > 80
                || p.name.contains(char::is_control)
                || self.profiles[..index]
                    .iter()
                    .any(|other| other.name.eq_ignore_ascii_case(&p.name))
                || p.brightness > 100
                || p.hypershift.brightness.is_some_and(|value| value > 100)
                || p.hypershift.trigger.is_some_and(|scan| !can_hold(scan))
                || p.lights
                    .iter()
                    .chain(&p.hypershift.lights)
                    .any(|(&id, light)| id as usize >= ROWS * COLS || light.brightness > 100)
                || p.bindings
                    .iter()
                    .chain(&p.hypershift.bindings)
                    .any(|(&scan, binding)| {
                        scan == 0
                            || !KEYS.iter().any(|key| key.scan == scan)
                            || binding.validate().is_err()
                    })
            {
                return Err(invalid(
                    "A profile contains an invalid name, key, or assignment",
                ));
            }
        }
        Ok(())
    }

    pub fn restore(path: &Path) -> io::Result<Self> {
        let bytes = read_bounded(path)?;
        let config: Self = serde_json::from_slice(strip_bom(&bytes)).map_err(io::Error::other)?;
        config.validate()?;
        Ok(config)
    }

    pub fn commit(&self, path: &Path) -> io::Result<()> {
        self.validate()?;
        let data = self.bytes()?;
        let temp = StagedFile::write(path, &data)?;
        let backup = self
            .backup_folder
            .as_ref()
            .map(|directory| auto_backup(directory, &data))
            .transpose()?;
        if let Err(error) = temp.publish(path, true) {
            if let Some(backup) = backup {
                let _ = fs::remove_file(backup);
            }
            return Err(error);
        }
        Ok(())
    }

    pub fn export(&self, path: &Path) -> io::Result<()> {
        StagedFile::write(path, &self.bytes()?)?.publish(path, true)
    }

    fn bytes(&self) -> io::Result<Vec<u8>> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("Configuration is larger than 16 MiB"));
        }
        Ok(bytes)
    }
}

pub fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

const MAX_BYTES: u64 = 16 * 1024 * 1024;
static SEQ: AtomicU64 = AtomicU64::new(0);

pub fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_BYTES {
        return Err(invalid("File exceeds the 16 MiB import limit"));
    }
    Ok(data)
}

pub fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes)
}

struct StagedFile(PathBuf);

impl StagedFile {
    fn write(target: &Path, bytes: &[u8]) -> io::Result<Self> {
        let dir = target
            .parent()
            .ok_or_else(|| invalid("Invalid configuration path"))?;
        fs::create_dir_all(dir)?;
        loop {
            let path = dir.join(format!(
                ".keyweft-{}-{}.tmp",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new().create_new(true).write(true).open(&path) {
                Ok(mut file) => {
                    let staged = Self(path);
                    let result = file.write_all(bytes).and_then(|_| file.sync_all());
                    drop(file);
                    result?;
                    return Ok(staged);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn publish(&self, target: &Path, replace: bool) -> io::Result<()> {
        let flags = MOVEFILE_WRITE_THROUGH
            | if replace {
                MOVEFILE_REPLACE_EXISTING
            } else {
                0
            };
        let success = unsafe { MoveFileExW(wide(&self.0).as_ptr(), wide(target).as_ptr(), flags) };
        if success == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn auto_backup(directory: &Path, data: &[u8]) -> io::Result<PathBuf> {
    let mut utc = SYSTEMTIME::default();
    unsafe { GetSystemTime(&mut utc) };
    let stamp = format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}.{:03}Z",
        utc.wYear, utc.wMonth, utc.wDay, utc.wHour, utc.wMinute, utc.wSecond, utc.wMilliseconds,
    );
    let base = directory.join(format!("KeyWeft-{stamp}.json"));
    let staged = StagedFile::write(&base, data)?;
    for index in 0..10000 {
        let target = if index == 0 {
            base.clone()
        } else {
            directory.join(format!("KeyWeft-{stamp}-{index:04}.json"))
        };
        match staged.publish(&target, false) {
            Ok(()) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other(
        "Too many backup files share this timestamp",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backups_keep_each_complete_revision() {
        let directory = PathBuf::from("work")
            .canonicalize()
            .unwrap_or_else(|_| {
                let work = std::env::current_dir().unwrap().join("work");
                fs::create_dir_all(&work).unwrap();
                work
            })
            .join(format!("backup-test-{}", std::process::id()));
        let store = directory.join("config.json");
        let backups = directory.join("snapshots");
        let mut current = Config {
            backup_folder: Some(backups.clone()),
            ..Config::default()
        };
        current
            .active_mut()
            .bindings
            .insert(66, Binding::Text("Sample α".into()));
        current.commit(&store).unwrap();
        let first = fs::read_dir(&backups)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let first_bytes = fs::read(&first).unwrap();
        let before = current.clone();
        current.active_mut().lights.insert(
            1,
            Light {
                color: [2, 4, 6],
                brightness: 70,
            },
        );
        current.profiles.push(Profile {
            name: "Work".into(),
            ..Profile::default()
        });
        current.active = 1;
        current.commit(&store).unwrap();
        assert_eq!(fs::read(&first).unwrap(), first_bytes);
        assert_eq!(Config::restore(&first).unwrap(), before);
        assert_eq!(Config::restore(&store).unwrap(), current);
        let snapshots: Vec<_> = fs::read_dir(&backups)
            .unwrap()
            .map(|f| f.unwrap().path())
            .collect();
        assert_eq!(snapshots.len(), 2);
        let latest = snapshots.iter().find(|p| **p != first).unwrap();
        assert_eq!(Config::restore(latest).unwrap(), current);
        let manual = directory.join("manual.json");
        current.export(&manual).unwrap();
        assert_eq!(Config::restore(&manual).unwrap(), current);
        for path in snapshots.into_iter().chain([store, manual]) {
            fs::remove_file(path).unwrap();
        }
        fs::remove_dir(backups).unwrap();
        fs::remove_dir(directory).unwrap();
    }
}
