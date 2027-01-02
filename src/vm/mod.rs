//! Host-independent VM definitions. All disk sizes are binary mebibytes.
use serde::Serialize;
use std::path::PathBuf;

mod library;
mod qemu;
mod runtime;
mod storage;

pub use library::Library;
pub use runtime::{run, run_console};

fn random_id() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| format!("Cannot allocate a random identifier: {e}"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

pub const MIB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Acceleration {
    Native,
    Software,
}

impl Acceleration {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "native" => Ok(Self::Native),
            "software" => Ok(Self::Software),
            _ => Err("Acceleration must be native or software.".into()),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Software => "software",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed,
}

impl State {
    pub fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub name: String,
    pub cpus: u8,
    pub memory_mib: u32,
    pub disk_mib: u64,
    pub accel: Acceleration,
}

impl Config {
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=64).contains(&self.name.trim().chars().count())
            || self.name.chars().any(char::is_control)
        {
            return Err("Use a name with 1–64 characters and no control characters.".into());
        }
        if !(1..=64).contains(&self.cpus) {
            return Err("Choose between 1 and 64 virtual CPUs.".into());
        }
        if !(128..=262_144).contains(&self.memory_mib) {
            return Err("Memory must be between 128 and 262144 MiB.".into());
        }
        if !(64..=1_048_576).contains(&self.disk_mib) {
            return Err("Disk size must be between 64 and 1048576 MiB.".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Vm {
    pub id: String,
    pub name: String,
    pub cpus: u8,
    pub memory_mib: u32,
    pub disk_mib: u64,
    pub accel: Acceleration,
    pub state: State,
    pub last_error: Option<String>,
}

/// Boot media are intentionally scoped to one run. Omitting them boots only the VM disk.
#[derive(Clone, Debug, Default)]
pub struct RunOptions {
    pub window: bool,
    pub iso: Option<PathBuf>,
    pub kernel: Option<PathBuf>,
    pub initrd: Option<PathBuf>,
    pub append: Option<String>,
}
