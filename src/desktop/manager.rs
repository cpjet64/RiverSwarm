//! Windows presentation and ownership of the VMs launched by this desktop.
use std::thread::{self, JoinHandle};

use riverswarm::vm::{self, Acceleration, Library, RunOptions, State, Vm};

use super::{controls::Controls, vm_controls::*};

struct Job {
    id: String,
    name: String,
    starting: bool,
    worker: JoinHandle<Result<(), String>>,
}

enum Action {
    Start(RunOptions),
    Stop { force: bool },
}

#[derive(Default)]
pub(super) struct Manager {
    machines: Vec<Vm>,
    jobs: Vec<Job>,
    editing: bool,
    available: bool,
}

impl Manager {
    pub fn pending(&self) -> bool {
        !self.jobs.is_empty()
    }

    pub fn polling(&self) -> bool {
        self.pending() || (!self.editing && self.machines.iter().any(|m| m.state.active()))
    }

    fn selected(&self, ui: &Controls) -> Option<&Vm> {
        self.machines.get(ui.selected()?)
    }

    fn busy(&self, machine: &Vm) -> bool {
        self.jobs.iter().any(|j| j.id == machine.id)
    }

    fn stopping(&self, machine: &Vm) -> bool {
        self.jobs.iter().any(|j| j.id == machine.id && !j.starting)
    }

    pub fn refresh(&mut self, ui: &Controls, preferred: Option<&str>, force: bool) {
        let result = Library::open_default()
            .and_then(|lib| lib.list())
            .and_then(|machines| {
                if force || !self.available || self.machines != machines {
                    self.populate(ui, machines, preferred)?;
                }
                Ok(())
            });
        if let Err(error) = result {
            self.machines.clear();
            self.available = false;
            self.select(ui);
            ui.text(MESSAGE, &format!("Cannot read the VM library. {error}"));
        }
    }

    fn populate(
        &mut self,
        ui: &Controls,
        machines: Vec<Vm>,
        preferred: Option<&str>,
    ) -> Result<(), String> {
        let previous = self.selected(ui).map(|m| m.id.as_str());
        let requested = preferred.or(previous);
        let index = machines
            .iter()
            .position(|m| Some(m.id.as_str()) == requested)
            .unwrap_or(0);
        let rows: Vec<_> = machines
            .iter()
            .map(|m| format!("{:?}     {}", m.state, m.name))
            .collect();
        ui.rows(&rows, index)?;
        self.machines = machines;
        self.available = true;
        self.select(ui);
        Ok(())
    }

    pub fn select(&self, ui: &Controls) {
        if self.editing {
            return;
        }
        ui.library(self.available, self.machines.is_empty());
        let selected = self.selected(ui);
        let idle = selected.is_some_and(|m| !m.state.active() && !self.busy(m));
        let can_stop = selected.filter(|m| !self.stopping(m));
        ui.enable(START, idle);
        ui.enable(ISO, idle);
        ui.enable(REMOVE, idle);
        ui.enable(STOP, can_stop.is_some_and(|m| m.state == State::Running));
        ui.enable(FORCE, can_stop.is_some_and(|m| m.state.active()));
        let Some(machine) = selected else {
            ui.text(DETAILS, "");
            ui.text(MESSAGE, "No VM selected.");
            return;
        };
        let accel = match machine.accel {
            Acceleration::Native => "Windows Hypervisor Platform",
            Acceleration::Software => "Software emulation",
        };
        ui.text(
            DETAILS,
            &format!(
                "{} vCPU  ·  {} MiB RAM  ·  {} MiB disk\r\n{}",
                machine.cpus, machine.memory_mib, machine.disk_mib, accel
            ),
        );
        let message = match machine.state {
            State::Stopping => "Waiting for the guest to shut down.",
            State::Starting => "Starting the guest. Keep RiverSwarm open.",
            State::Running => machine
                .last_error
                .as_deref()
                .unwrap_or("Running. Shut down the guest before closing or updating RiverSwarm."),
            _ if self.busy(machine) => "Waiting for the VM operation to finish.",
            State::Failed => machine
                .last_error
                .as_deref()
                .unwrap_or("The guest could not run."),
            State::Stopped => {
                "Stopped. Start from disk to boot an installed OS, or choose an ISO for this boot."
            }
        };
        ui.text(MESSAGE, message);
    }

    pub fn command(&mut self, ui: &Controls, id: i32) {
        if let Err(error) = self.perform(ui, id) {
            ui.text(MESSAGE, &error);
        }
    }

    fn perform(&mut self, ui: &Controls, id: i32) -> Result<(), String> {
        if self.editing {
            return match id {
                CREATE => self.create(ui),
                CANCEL => {
                    self.editing = false;
                    ui.editor(false);
                    self.refresh(ui, None, true);
                    ui.focus(NEW);
                    Ok(())
                }
                _ => Ok(()),
            };
        }
        match id {
            NEW if self.available => {
                self.editing = true;
                ui.editor(true);
            }
            REFRESH => self.refresh(ui, None, true),
            START | ISO | STOP | FORCE | REMOVE => {
                let machine = self.selected(ui).ok_or("Select a VM first.")?.clone();
                self.action(ui, &machine, id)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn create(&mut self, ui: &Controls) -> Result<(), String> {
        let config = ui.config()?;
        config.validate()?;
        let machine = Library::open_default()?.create(config)?;
        self.editing = false;
        ui.editor(false);
        self.refresh(ui, Some(&machine.id), true);
        if self.available {
            ui.focus(LIST);
            ui.text(
                MESSAGE,
                "Created an empty disk. Choose Start from ISO to install a guest operating system.",
            );
        }
        Ok(())
    }

    fn action(&mut self, ui: &Controls, m: &Vm, id: i32) -> Result<(), String> {
        let idle = !m.state.active() && !self.busy(m);
        match id {
            START | ISO if idle => {
                let iso = if id == ISO {
                    let Some(file) = ui.choose_iso()? else {
                        return Ok(());
                    };
                    Some(file)
                } else {
                    None
                };
                self.submit(ui, m, Action::Start(RunOptions {
                    window: true,
                    iso,
                    ..RunOptions::default()
                }))?;
            }
            STOP if m.state == State::Running && !self.stopping(m) => {
                self.submit(ui, m, Action::Stop { force: false })?;
            }
            FORCE if m.state.active() && !self.stopping(m) => {
                if ui.confirm(&format!(
                    "Force stop “{}”?\n\nYou may lose unsaved work or damage the virtual disk. Try Shut down first.", m.name
                )) {
                    self.submit(ui, m, Action::Stop { force: true })?;
                }
            }
            REMOVE if idle => {
                if ui.confirm(&format!(
                    "Remove “{}”?\n\nThis permanently deletes its virtual disk and all data on it. This cannot be undone.", m.name
                )) {
                    let result = Library::open_default()?.delete(&m.id);
                    // A committed removal may still report an error cleaning up its disk.
                    self.refresh(ui, None, true);
                    result?;
                    if self.available {
                        ui.focus(if self.machines.is_empty() { NEW } else { LIST });
                        ui.text(MESSAGE, &format!("Removed “{}” and its virtual disk.", m.name));
                    }
                }
            }
            _ => return Err("This action is unavailable. Refresh the VM list.".into()),
        }
        Ok(())
    }

    fn submit(&mut self, ui: &Controls, m: &Vm, action: Action) -> Result<(), String> {
        let starting = matches!(action, Action::Start(_));
        let id = m.id.clone();
        let worker = thread::Builder::new()
            .name("vm-operation".into())
            .spawn(move || {
                let mut library = Library::open_default()?;
                match action {
                    Action::Start(options) => vm::run(&mut library, &id, options),
                    Action::Stop { force } => library.stop(&id, force),
                }
            })
            .map_err(|e| format!("Could not start the VM operation. {e}"))?;
        self.jobs.push(Job {
            id: m.id.clone(),
            name: m.name.clone(),
            starting,
            worker,
        });
        self.select(ui);
        ui.focus(LIST);
        ui.text(
            MESSAGE,
            if starting {
                "Starting the guest…"
            } else {
                "Requesting shutdown…"
            },
        );
        Ok(())
    }

    pub fn poll(&mut self, ui: &Controls) {
        if !self.polling() {
            return;
        }
        let mut completed = false;
        let mut reports = Vec::new();
        while let Some(index) = self.jobs.iter().position(|job| job.worker.is_finished()) {
            let job = self.jobs.swap_remove(index);
            let result = job
                .worker
                .join()
                .unwrap_or_else(|_| Err("The VM worker stopped unexpectedly.".into()));
            if let Err(error) = result {
                reports.push(format!("{} — {error}", job.name));
            }
            completed = true;
        }
        if !self.editing {
            self.refresh(ui, None, completed);
        }
        if !reports.is_empty() {
            ui.text(MESSAGE, &reports.join("\r\n"));
        }
    }
}

#[cfg(test)]
#[path = "../../tests/windows-delivery/vm_state.rs"]
mod tests;
