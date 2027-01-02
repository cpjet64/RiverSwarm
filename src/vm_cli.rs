use riverswarm::vm::{self, Acceleration, Config, Library, RunOptions};
use std::{
    collections::HashSet,
    io::{self, Read, Write},
    sync::mpsc,
    thread,
};

const HELP: &str = "\
Usage: riverswarm vm <command>

  create NAME [--cpus N] [--memory-mib N] [--disk-mib N] [--accel native|software]
  list
  show ID
  run ID [--window] [--iso FILE] [--kernel FILE [--initrd FILE] [--append TEXT]]
  stop ID [--force]
  delete ID --confirm ID

Development preview for disposable test guests only. Back up any data first.
Each VM gets one private x86_64 disk and no network. Creation defaults to
2 CPUs, 1024 MiB RAM, an 8192 MiB sparse disk and native acceleration.
Run stays in the foreground. Use another terminal for stop. Without --window
the guest serial console uses stdin/stdout. Omit all media to boot from disk.
Normal stop requests ACPI poweroff. Force and delete can destroy guest data.
Set RIVERSWARM_QEMU to the absolute QEMU executable path if needed.";

fn output(data: impl serde::Serialize) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string(&data).map_err(|e| e.to_string())?
    );
    Ok(())
}

fn options(
    args: &[String],
    window: bool,
    mut set: impl FnMut(&str, &str) -> Result<(), String>,
) -> Result<(), String> {
    let mut seen = HashSet::new();
    let mut items = args.iter();
    while let Some(key) = items.next() {
        if !key.starts_with("--") || !seen.insert(key) {
            return Err(format!("Unexpected or repeated option: {key}"));
        }
        let value = if window && key == "--window" {
            ""
        } else {
            items
                .next()
                .ok_or_else(|| format!("Missing value for {key}."))?
        };
        set(key, value)?;
    }
    Ok(())
}

fn create(name: &str, args: &[String]) -> Result<(), String> {
    let mut config = Config {
        name: name.into(),
        cpus: 2,
        memory_mib: 1024,
        disk_mib: 8192,
        accel: Acceleration::Native,
    };
    options(args, false, |key, value| {
        match key {
            "--cpus" => config.cpus = value.parse().map_err(|_| "Invalid CPU count.")?,
            "--memory-mib" => {
                config.memory_mib = value.parse().map_err(|_| "Invalid memory size.")?
            }
            "--disk-mib" => config.disk_mib = value.parse().map_err(|_| "Invalid disk size.")?,
            "--accel" => config.accel = Acceleration::parse(value)?,
            _ => return Err(format!("Unknown create option: {key}")),
        }
        Ok(())
    })?;
    config.validate()?;
    output(Library::open_default()?.create(config)?)
}

fn console(sender: mpsc::SyncSender<Vec<u8>>) {
    let mut bytes = [0; 4096];
    let mut stdin = io::stdin().lock();
    loop {
        match stdin.read(&mut bytes) {
            Ok(0) => break,
            Ok(n) => {
                if sender.send(bytes[..n].to_vec()).is_err() {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn forward_output(bytes: mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    for chunk in bytes {
        stdout.write_all(&chunk)?;
        stdout.flush()?;
    }
    Ok(())
}

fn attach_console(library: &mut Library, id: &str, media: RunOptions) -> Result<(), String> {
    // stdin or stdout may stay blocked on another program after poweroff.
    // Keep both away from the VM control loop and out of the desktop.
    let (tx, input) = mpsc::sync_channel(8);
    thread::Builder::new()
        .name("console-input".into())
        .spawn(move || console(tx))
        .map_err(|e| format!("Cannot start console reader: {e}"))?;
    let (output, bytes) = mpsc::sync_channel(256);
    let (finished, complete) = mpsc::channel();
    thread::Builder::new()
        .name("console-output".into())
        .spawn(move || {
            let _ = finished.send(forward_output(bytes));
        })
        .map_err(|e| format!("Cannot start console writer: {e}"))?;
    let (diagnostics, messages) = mpsc::sync_channel::<String>(16);
    let (drained, closed) = mpsc::channel();
    thread::Builder::new()
        .name("console-diagnostics".into())
        .spawn(move || {
            for message in messages {
                if writeln!(io::stderr(), "{message}").is_err() {
                    break;
                }
            }
            let _ = drained.send(());
        })
        .map_err(|e| format!("Cannot start diagnostics writer: {e}"))?;
    let result = vm::run_console(library, id, media, input, output, diagnostics.clone());
    if !matches!(
        complete.recv_timeout(std::time::Duration::from_secs(1)),
        Ok(Ok(()))
    ) {
        let _ = diagnostics
            .try_send("The guest console disconnected before all output was delivered.".into());
    }
    drop(diagnostics);
    let _ = closed.recv_timeout(std::time::Duration::from_secs(1));
    result
}

fn run(id: &str, args: &[String]) -> Result<(), String> {
    let mut media = RunOptions::default();
    options(args, true, |key, value| {
        match key {
            "--window" => media.window = true,
            "--iso" => media.iso = Some(value.into()),
            "--kernel" => media.kernel = Some(value.into()),
            "--initrd" => media.initrd = Some(value.into()),
            "--append" => media.append = Some(value.into()),
            _ => return Err(format!("Unknown run option: {key}")),
        }
        Ok(())
    })?;
    let mut library = Library::open_default()?;
    if media.window {
        return vm::run(&mut library, id, media);
    }
    attach_console(&mut library, id, media)
}

pub fn dispatch(args: &[String]) -> Result<(), String> {
    match args {
        [] => {
            println!("{HELP}");
            Ok(())
        }
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{HELP}");
            Ok(())
        }
        [verb] if verb == "list" => output(Library::open_default()?.list()?),
        [verb, id] if verb == "show" => output(Library::open_default()?.get(id)?),
        [verb, name, rest @ ..] if verb == "create" && !name.starts_with("--") => {
            create(name, rest)
        }
        [verb, id, rest @ ..] if verb == "run" => run(id, rest),
        [verb, id, rest @ ..] if verb == "stop" && (rest.is_empty() || rest == ["--force"]) => {
            let force = !rest.is_empty();
            Library::open_default()?.stop(id, force)?;
            output(serde_json::json!({"id":id, "requested":if force {"force"} else {"shutdown"}}))
        }
        [verb, id, confirm, copy] if verb == "delete" && confirm == "--confirm" && id == copy => {
            Library::open_default()?.delete(id)?;
            output(serde_json::json!({"deleted":id}))
        }
        [verb, ..] if verb == "delete" => Err(
            "Deletion requires vm delete ID --confirm ID. It permanently removes the VM disk."
                .into(),
        ),
        _ => Err("Unknown arguments. Run riverswarm vm --help for usage.".into()),
    }
}
