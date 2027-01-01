use super::settings::save_json;
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy)]
pub struct Moment {
    pub mono: Instant,
    pub epoch: Option<u64>,
}
impl Moment {
    pub fn now() -> Self {
        Self {
            mono: Instant::now(),
            epoch: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|v| v.as_secs()),
        }
    }
}

pub struct Cadence(PathBuf);
impl Cadence {
    pub fn new(settings: &Path) -> Self {
        Self(settings.with_file_name("last-update-check.json"))
    }

    fn lock(&self) -> Result<File, String> {
        let parent = self
            .0
            .parent()
            .ok_or("Missing update settings directory.")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let path = parent.join("update-cadence.lock");
        for attempt in 0..10 {
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(&path)
            {
                Ok(file) => return Ok(file),
                Err(e) if e.raw_os_error() == Some(32) && attempt < 9 => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => return Err(format!("Cannot access the saved update schedule: {e}")),
            }
        }
        unreachable!()
    }

    pub fn record(&self, now: Moment) -> Result<(), String> {
        let _lock = self.lock()?;
        self.write(now)
    }

    fn write(&self, now: Moment) -> Result<(), String> {
        let time = now.epoch.ok_or("The system clock is invalid.")?;
        save_json(&self.0, &serde_json::json!(time))
            .map_err(|e| format!("Could not save the update schedule. {e}"))
    }

    pub fn remaining(&self, interval: Duration, now: Moment) -> Result<Duration, String> {
        let _lock = self.lock()?;
        self.delay(interval, now)
    }

    fn delay(&self, interval: Duration, now: Moment) -> Result<Duration, String> {
        let bytes = match fs::read(&self.0) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Duration::ZERO),
            Err(e) => return Err(e.to_string()),
            Ok(bytes) => bytes,
        };
        let current = now.epoch.ok_or("The system clock is invalid.")?;
        match serde_json::from_slice::<u64>(&bytes).ok() {
            Some(last) if last <= current => {
                Ok(interval.saturating_sub(Duration::from_secs(current - last)))
            }
            // Rebase the deadline once when the clock moves backwards.
            _ => {
                self.write(now)?;
                Ok(interval)
            }
        }
    }

    pub fn reserve(
        &self,
        now: Moment,
        interval: Duration,
        automatic: bool,
    ) -> Result<Option<Duration>, String> {
        let _lock = self.lock()?;
        if automatic {
            let delay = self.delay(interval, now)?;
            if !delay.is_zero() {
                return Ok(Some(delay));
            }
        }
        self.write(now)?;
        Ok(None)
    }
}
