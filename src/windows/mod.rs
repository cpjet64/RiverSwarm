mod api;
mod processor;

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Hypervisor::*;
use windows_sys::Win32::System::Memory::*;

use api::{Api, check};

pub fn probe() -> Result<(), String> {
    // A separate process bounds even a stalled WHP call and owns all partition resources.
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut child = Command::new(executable)
        .arg("--whp-worker")
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot start the hypervisor probe: {e}"))?;
    let start = Instant::now();
    let failure = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("Hypervisor probe exited with {status}.")),
            Err(e) => break format!("Cannot wait for the hypervisor probe: {e}"),
            Ok(None) if start.elapsed() >= Duration::from_secs(10) => {
                break "Hypervisor probe timed out.".to_string();
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    child
        .kill()
        .map_err(|e| format!("{failure} Cannot terminate the probe: {e}"))?;
    child
        .wait()
        .map_err(|e| format!("{failure} Cannot reap the probe: {e}"))?;
    Err(failure)
}

const PROGRAM: [u8; 7] = [0xb8, 0x50, 0x43, 0x83, 0xc0, 0x03, 0xf4]; // mov ax,4350h; add ax,3; hlt

pub fn execute() -> Result<(), String> {
    let api = Api::load()?;
    let mut capability: WHV_CAPABILITY = WHV_CAPABILITY::default();
    let mut length = 0;
    unsafe {
        check(
            "WHvGetCapability",
            (api.capability)(
                WHvCapabilityCodeHypervisorPresent,
                (&raw mut capability).cast(),
                size_of::<WHV_CAPABILITY>() as u32,
                &mut length,
            ),
        )?;
        if length < 4 || capability.HypervisorPresent == 0 {
            return Err("Windows Hypervisor Platform reports no active hypervisor.".into());
        }
    }
    let memory = GuestPage::new()?;
    let mut partition = 0;
    unsafe { check("WHvCreatePartition", (api.create)(&mut partition))? };
    let result = run_partition(&api, partition, memory.0);
    // Deleting the partition releases its VP and unmaps its GPA before backing memory is freed.
    let deleted = unsafe { check("WHvDeletePartition", (api.delete)(partition)) };
    if let Err(error) = deleted {
        // The worker will exit immediately. Leave the page valid until OS process cleanup.
        std::mem::forget(memory);
        return Err(error);
    }
    result?;
    println!("WHP x64: private virtual CPU halted with AX=0x4353.");
    Ok(())
}

struct GuestPage(*mut c_void);

impl GuestPage {
    fn new() -> Result<Self, String> {
        let page = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                4096,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        if page.is_null() {
            return Err(format!("VirtualAlloc: {}", std::io::Error::last_os_error()));
        }
        // VirtualAlloc returns a committed zeroed page; the fixed program fits inside it.
        unsafe { std::ptr::copy_nonoverlapping(PROGRAM.as_ptr(), page.cast(), PROGRAM.len()) };
        Ok(Self(page))
    }
}

impl Drop for GuestPage {
    fn drop(&mut self) {
        unsafe { VirtualFree(self.0, 0, MEM_RELEASE) };
    }
}

fn run_partition(
    api: &Api,
    partition: WHV_PARTITION_HANDLE,
    page: *mut c_void,
) -> Result<(), String> {
    let count = 1u32;
    unsafe {
        check(
            "WHvSetPartitionProperty",
            (api.property)(
                partition,
                WHvPartitionPropertyCodeProcessorCount,
                (&raw const count).cast(),
                4,
            ),
        )?;
        check("WHvSetupPartition", (api.setup)(partition))?;
        check(
            "WHvMapGpaRange",
            (api.map)(
                partition,
                page,
                0,
                4096,
                WHvMapGpaRangeFlagRead | WHvMapGpaRangeFlagExecute,
            ),
        )?;
        check(
            "WHvCreateVirtualProcessor",
            (api.create_vp)(partition, 0, 0),
        )?;
    }
    processor::run(api, partition)
}
