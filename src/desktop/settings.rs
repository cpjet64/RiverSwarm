use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

use super::wide_path;

const MINUTES_PER_DAY: u32 = 1440;
pub const MAX_MINUTES: u32 = MINUTES_PER_DAY * 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub automatic: bool,
    pub minutes: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            automatic: true,
            minutes: MINUTES_PER_DAY,
        }
    }
}

impl Policy {
    pub fn interval(self) -> Duration {
        Duration::from_secs(u64::from(self.minutes) * 60)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("Could not read update settings: {e}")),
        };
        let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        let automatic = value["automatic"].as_bool().ok_or_else(invalid)?;
        let minutes = value["minutes"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|v| (1..=MAX_MINUTES).contains(v))
            .ok_or_else(invalid)?;
        Ok(Self { automatic, minutes })
    }

    pub fn save(self, path: &Path) -> Result<(), String> {
        let bytes = serde_json::json!({"automatic": self.automatic, "minutes": self.minutes});
        save_json(path, &bytes)
    }
}

pub fn save_json(path: &Path, bytes: &serde_json::Value) -> Result<(), String> {
    let parent = path.parent().ok_or("Missing settings directory.")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let suffix = SERIAL.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".updates-{}-{suffix}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Could not save update settings: {e}"))?;
    let write = writeln!(file, "{bytes}").and_then(|()| file.sync_all());
    drop(file);
    let result = write.and_then(|()| {
        let ok = unsafe {
            MoveFileExW(
                wide_path(&tmp).as_ptr(),
                wide_path(path).as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    });
    if let Err(e) = result {
        let _ = fs::remove_file(tmp);
        return Err(format!("Could not save update settings: {e}"));
    }
    Ok(())
}

fn invalid() -> String {
    "The saved update settings are invalid. Automatic checks are off until you save settings."
        .into()
}

pub fn path() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is unavailable.")?;
    let path = PathBuf::from(local);
    if !path.is_absolute() {
        return Err("LOCALAPPDATA must be an absolute path.".into());
    }
    Ok(path.join("RiverSwarm").join("updates.json"))
}
