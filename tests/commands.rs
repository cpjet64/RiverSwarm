use std::process::Command;

fn command() -> Command {
    let process = Command::new(env!("CARGO_BIN_EXE_riverswarm"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut process = process;
        process.creation_flags(0x08000000);
        process
    }
    #[cfg(not(windows))]
    process
}

#[test]
fn reports_its_build_version() {
    let output = command().arg("--version").output().unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        concat!("RiverSwarm ", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn unexpected_arguments_do_not_launch_a_guest() {
    let output = command()
        .args(["probe", "unexpected-image"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("Unknown arguments")
    );
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
#[ignore = "requires an enabled Windows Hypervisor Platform on a physical or nested-capable x64 host"]
fn private_vcpu_runs_arithmetic_and_halts() {
    let output = command().arg("probe").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "WHP x64: private virtual CPU halted with AX=0x4353."
    );
}
