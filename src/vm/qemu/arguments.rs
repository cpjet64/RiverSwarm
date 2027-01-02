use crate::vm::{Acceleration, RunOptions, Vm, storage::validate_path};
use serde_json::json;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn executable() -> Result<PathBuf, String> {
    let path = if let Some(custom) = env::var_os("RIVERSWARM_QEMU") {
        PathBuf::from(custom)
    } else {
        let locations: &[&str] = match env::consts::OS {
            "windows" => &[r"C:\Program Files\qemu\qemu-system-x86_64.exe"],
            "macos" => &[
                "/opt/homebrew/bin/qemu-system-x86_64",
                "/usr/local/bin/qemu-system-x86_64",
            ],
            "linux" => &[
                "/usr/bin/qemu-system-x86_64",
                "/usr/local/bin/qemu-system-x86_64",
            ],
            _ => &[],
        };
        locations
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
            .ok_or(
                "Install QEMU for x86_64 or set RIVERSWARM_QEMU to the absolute executable path.",
            )?
    };
    validate_path(&path)?;
    if !path.is_file()
        || (cfg!(windows)
            && !path
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("exe")))
    {
        return Err("RIVERSWARM_QEMU must point to the QEMU executable.".into());
    }
    Ok(path)
}

pub(super) fn accelerator(
    mode: Acceleration,
    os: &str,
    arch: &str,
) -> Result<&'static str, String> {
    if mode == Acceleration::Software {
        return Ok("tcg");
    }
    match (os, arch) {
        ("windows", "x86_64") => Ok("whpx"),
        ("macos", "x86_64") => Ok("hvf"),
        ("linux", "x86_64") => Ok("kvm"),
        _ => Err("Native x86_64 acceleration requires a supported x86_64 host. Choose software emulation explicitly.".into()),
    }
}

fn local_file(path: &Path, role: &str) -> Result<String, String> {
    let path = std::path::absolute(path).map_err(|e| format!("{role}: {e}"))?;
    validate_path(&path)?;
    let info =
        fs::symlink_metadata(&path).map_err(|e| format!("{role} {}: {e}", path.display()))?;
    if !info.is_file() || info.len() == 0 {
        return Err(format!("{role} must be a nonempty local file."));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(format!("{role} must not be a reparse point."));
        }
    }
    let path = path.to_str().ok_or("Use Unicode file paths.")?;
    if path.chars().any(char::is_control) {
        return Err(format!("{role} path contains a control character."));
    }
    Ok(path.into())
}

// A structured raw file node prevents image-format probing and keeps filenames
// containing commas and options out of QEMU's key=value parser.
fn device(name: &str, path: String, readonly: bool) -> String {
    json!({
        "driver": "raw", "node-name": name, "read-only": readonly,
        "file": { "driver":"file", "filename":path }
    })
    .to_string()
}

fn boot(command: &mut Command, disk: &Path, options: &RunOptions) -> Result<(), String> {
    let os = local_file(disk, "VM disk")?;
    command.arg("-blockdev").arg(device("system", os, false));
    let priority = if let Some(iso) = &options.iso {
        command
            .arg("-blockdev")
            .arg(device("install", local_file(iso, "ISO")?, true))
            .args(["-device", "ide-cd,bus=ide.1,drive=install,bootindex=1"]);
        2
    } else {
        1
    };
    command
        .arg("-device")
        .arg(format!("virtio-blk-pci,drive=system,bootindex={priority}"));
    if let Some(kernel) = &options.kernel {
        command.arg("-kernel").arg(local_file(kernel, "Kernel")?);
    } else if options.initrd.is_some() || options.append.is_some() {
        return Err("Use --kernel with --initrd or --append.".into());
    }
    if let Some(initrd) = &options.initrd {
        command
            .arg("-initrd")
            .arg(local_file(initrd, "Initial RAM disk")?);
    }
    if let Some(args) = &options.append {
        if args.len() > 4096 || args.chars().any(char::is_control) {
            return Err(
                "Kernel command line must be at most 4096 bytes with no control characters.".into(),
            );
        }
        command.arg("-append").arg(args);
    }
    Ok(())
}

pub(super) fn command(
    program: &Path,
    vm: &Vm,
    disk: &Path,
    options: &RunOptions,
    accel: &str,
) -> Result<Command, String> {
    #[cfg(not(target_os = "macos"))]
    let mut cmd = Command::new(program);
    #[cfg(target_os = "macos")]
    let mut cmd = {
        // The CLI's guardian owns the engine and reaps it on parent loss.
        let mut owner = Command::new(env::current_exe().map_err(|e| e.to_string())?);
        owner.arg("--qemu-guardian").env("RIVERSWARM_QEMU", program);
        owner
    };
    cmd.args([
        "-no-user-config",
        "-nodefaults",
        "-machine",
        "pc",
        "-accel",
        accel,
    ])
    .arg("-smp")
    .arg(vm.cpus.to_string())
    .arg("-m")
    .arg(vm.memory_mib.to_string())
    .args([
        "-nic", "none", "-vga", "std", "-monitor", "none", "-qmp", "stdio",
    ])
    .args(["-no-reboot", "-no-shutdown", "-S"]);
    if matches!(accel, "kvm" | "hvf") {
        cmd.args(["-cpu", "host"]);
    }
    let display = match (options.window, env::consts::OS) {
        (false, _) => "none",
        (true, "macos") => "cocoa",
        (true, _) => "gtk,window-close=off",
    };
    cmd.args(["-display", display]);
    // Use a generated identifier. User-provided names cannot add options.
    cmd.arg("-name").arg(format!("RiverSwarm-{}", &vm.id[..8]));
    boot(&mut cmd, disk, options)?;
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_host_has_explicit_native_and_emulated_paths() {
        for (os, expected) in [("windows", "whpx"), ("macos", "hvf"), ("linux", "kvm")] {
            assert_eq!(
                accelerator(Acceleration::Native, os, "x86_64").unwrap(),
                expected
            );
            assert!(accelerator(Acceleration::Native, os, "aarch64").is_err());
            for arch in ["x86_64", "aarch64"] {
                assert_eq!(
                    accelerator(Acceleration::Software, os, arch).unwrap(),
                    "tcg"
                );
            }
        }
        assert!(accelerator(Acceleration::Native, "unknown", "x86_64").is_err());
    }
}
