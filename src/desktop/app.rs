use std::{path::PathBuf, time::Instant};

use super::{
    cadence::{Cadence, Moment},
    controls::{self, Controls},
    manager::Manager,
    settings::Policy,
    vm_controls,
};

pub enum Outcome {
    Current,
    Offer { version: String, notes: String },
    HandedOff,
}

pub trait Updater {
    fn check(&mut self) -> Result<(), String>;
    fn apply(&mut self, version: &str) -> Result<(), String>;
    fn poll(&mut self) -> Option<Result<Outcome, String>>;
    fn cancel(&mut self);
}

pub struct App {
    pub controls: Controls,
    manager: Manager,
    updater: Box<dyn Updater>,
    path: PathBuf,
    policy: Policy,
    due: Instant,
    cadence: Cadence,
    offer: Option<String>,
    checking: bool,
    handing_off: bool,
}

impl App {
    pub fn new(controls: Controls, path: PathBuf, updater: Box<dyn Updater>, now: Moment) -> Self {
        let (policy, message) = match Policy::read(&path) {
            Ok(p) if p.automatic => (p, "Automatic update checks are enabled.".into()),
            Ok(p) => (p, "Automatic update checks are off.".into()),
            Err(message) => (
                Policy {
                    automatic: false,
                    ..Policy::default()
                },
                message,
            ),
        };
        let cadence = Cadence::new(&path);
        let due = now.mono
            + cadence
                .remaining(policy.interval(), now)
                .unwrap_or(policy.interval());
        controls.put_policy(policy);
        controls.text(controls::STATUS, &message);
        Self {
            controls,
            manager: Manager::default(),
            updater,
            path,
            policy,
            due,
            cadence,
            offer: None,
            checking: false,
            handing_off: false,
        }
    }

    pub fn open_library(&mut self) {
        self.manager.refresh(&self.controls, None, true);
    }

    pub fn can_close(&self) -> bool {
        if self.manager.pending() {
            self.controls.text(vm_controls::MESSAGE, "Keep RiverSwarm open until its VMs have shut down. Wait for any pending operations to finish.");
            return false;
        }
        true
    }

    fn update_buttons(&self) {
        let available = self.offer.is_some() && !self.checking && !self.handing_off;
        self.controls.enable(controls::DEFER, available);
        self.controls
            .enable(controls::UPDATE, available && !self.manager.pending());
    }

    pub fn tick(&mut self, now: Moment) -> bool {
        self.manager.poll(&self.controls);
        if let Some(result) = self.updater.poll() {
            self.checking = false;
            self.handing_off = false;
            self.controls.enable(controls::CHECK, true);
            self.controls.enable(controls::SAVE, true);
            match result {
                Ok(Outcome::HandedOff) => {
                    // Keep queued VM commands out until the posted WM_CLOSE is dispatched.
                    self.handing_off = true;
                    return true;
                }
                Ok(Outcome::Current) => self.message("No newer stable release is available."),
                Ok(Outcome::Offer { version, notes }) => {
                    self.message(&format!("RiverSwarm {version} is available."));
                    self.controls.text(
                        controls::NOTES,
                        &notes.replace("\r\n", "\n").replace('\n', "\r\n"),
                    );
                    self.offer = Some(version);
                }
                Err(error) => self.message(&error),
            }
        }
        self.update_buttons();
        if self.policy.automatic
            && now.mono >= self.due
            && self.offer.is_none()
            && !self.checking
            && !self.handing_off
        {
            self.scheduled_check(now);
        }
        false
    }

    pub fn timer_delay(&self, now: Moment) -> Option<u32> {
        if self.checking || self.handing_off {
            return Some(200);
        }
        let update = (self.policy.automatic && self.offer.is_none()).then(|| {
            let delay = self.due.saturating_duration_since(now.mono).as_millis();
            delay.clamp(10, i32::MAX as u128) as u32
        });
        if self.manager.polling() {
            Some(update.unwrap_or(1000).min(1000))
        } else {
            update
        }
    }

    pub fn command(&mut self, id: i32, now: Moment) {
        if self.handing_off {
            return;
        }
        match id {
            controls::CHECK if !self.checking => self.check(now, false),
            controls::SAVE => self.save(now),
            controls::DEFER => {
                self.offer = None;
                self.controls.offer(false);
                self.controls.text(controls::NOTES, "");
                self.due = now.mono + self.policy.interval();
                match self.cadence.record(now) {
                    Ok(()) => self.message("Update deferred. You can check again at any time."),
                    Err(e) => self.message(&format!("Deferred for this session. {e}")),
                }
            }
            controls::UPDATE if !self.checking && !self.manager.pending() => {
                if let Some(version) = &self.offer {
                    match self.updater.apply(version) {
                        Ok(()) => {
                            self.handing_off = true;
                            self.controls.offer(false);
                            self.controls.enable(controls::CHECK, false);
                            self.controls.enable(controls::SAVE, false);
                            self.message("Downloading and verifying the update…");
                        }
                        Err(error) => self.message(&error),
                    }
                }
            }
            vm_controls::LIST => self.manager.select(&self.controls),
            _ => {
                self.manager.command(&self.controls, id);
                self.update_buttons();
            }
        }
    }

    fn scheduled_check(&mut self, now: Moment) {
        // Another running installation may have saved different settings.
        match Policy::read(&self.path) {
            Ok(policy) => {
                if policy != self.policy {
                    self.policy = policy;
                    self.controls.put_policy(policy);
                    self.due = now.mono
                        + self
                            .cadence
                            .remaining(policy.interval(), now)
                            .unwrap_or(policy.interval());
                }
                if !policy.automatic {
                    self.message("Automatic checks are off. Manual checks are available.");
                } else if now.mono >= self.due {
                    self.check(now, true);
                }
            }
            Err(error) => {
                self.policy.automatic = false;
                self.controls.put_policy(self.policy);
                self.message(&error);
            }
        }
    }

    fn check(&mut self, now: Moment, scheduled: bool) {
        self.due = now.mono + self.policy.interval();
        self.offer = None;
        self.controls.offer(false);
        self.controls.text(controls::NOTES, "");
        match self.cadence.reserve(now, self.policy.interval(), scheduled) {
            Ok(Some(delay)) => {
                self.due = now.mono + delay;
                return;
            }
            Ok(None) => {}
            Err(e) => {
                self.message(&e);
                return;
            }
        }
        match self.updater.check() {
            Ok(()) => {
                self.checking = true;
                self.controls.enable(controls::CHECK, false);
                self.message("Checking for a RiverSwarm release…");
            }
            Err(error) => self.message(&error),
        }
    }

    fn save(&mut self, now: Moment) {
        let result = self
            .controls
            .policy(self.policy.minutes)
            .and_then(|p| p.save(&self.path).map(|()| p));
        match result {
            Err(e) => self.message(&e),
            Ok(policy) => {
                if !policy.automatic && self.checking {
                    self.updater.cancel();
                    self.checking = false;
                    self.controls.enable(controls::CHECK, true);
                }
                self.controls.put_policy(policy);
                let delay = if policy.automatic {
                    self.cadence
                        .remaining(policy.interval(), now)
                        .unwrap_or(policy.interval())
                } else {
                    policy.interval()
                };
                self.due = now.mono + delay;
                self.policy = policy;
                let message = if policy.automatic {
                    format!("Settings saved. Check every {} minutes.", policy.minutes)
                } else {
                    "Automatic checks are off. Manual checks are available.".into()
                };
                self.message(&message);
            }
        }
    }

    fn message(&self, value: &str) {
        self.controls.text(controls::STATUS, value);
    }
}

#[cfg(test)]
#[path = "../../tests/windows-delivery/vm_policy.rs"]
mod vm_policy;
