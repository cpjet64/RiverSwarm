use std::{
    fs::{self, File, OpenOptions},
    os::windows::fs::{FileExt, OpenOptionsExt},
    process::Stdio,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_TEMPORARY, FILE_FLAG_DELETE_ON_CLOSE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};

pub struct Diagnostic(File);
impl Diagnostic {
    pub fn new(event: &str) -> Result<Self, String> {
        let suffix = event.rsplit('.').next().ok_or("Missing update event ID.")?;
        let settings = super::settings::path()?;
        let parent = settings
            .parent()
            .ok_or("Missing update settings directory.")?;
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let path = parent.join(format!(".handoff-{suffix}.tmp"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .share_mode(FILE_SHARE_DELETE | FILE_SHARE_READ | FILE_SHARE_WRITE)
            .open(path)
            .map_err(|e| format!("Could not open updater diagnostics: {e}"))?;
        Ok(Self(file))
    }

    pub fn writer(&self) -> Result<Stdio, String> {
        self.0
            .try_clone()
            .map(Stdio::from)
            .map_err(|e| e.to_string())
    }

    pub fn detail(&self) -> String {
        let mut bytes = [0u8; 1500];
        let n = self.0.seek_read(&mut bytes, 0).unwrap_or(0);
        String::from_utf8_lossy(&bytes[..n])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(350)
            .collect()
    }
}
