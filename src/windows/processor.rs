use windows_sys::Win32::System::Hypervisor::*;

use super::api::{Api, check};

// WinHvPlatformDefs.h gives the SDK register union an explicit 16-byte alignment.
#[repr(align(16))]
struct Aligned<T>(T);

const _: () = assert!(size_of::<WHV_REGISTER_VALUE>() == 16);
const _: () = assert!(size_of::<WHV_RUN_VP_EXIT_CONTEXT>() == 224);

pub(super) fn run(api: &Api, partition: WHV_PARTITION_HANDLE) -> Result<(), String> {
    let names = [
        WHvX64RegisterCs,
        WHvX64RegisterRip,
        WHvX64RegisterRflags,
        WHvX64RegisterCr0,
        WHvX64RegisterRax,
    ];
    let mut registers = Aligned([WHV_REGISTER_VALUE::default(); 5]);
    registers.0[0].Segment = WHV_X64_SEGMENT_REGISTER {
        Base: 0,
        Limit: 0xffff,
        Selector: 0,
        Anonymous: WHV_X64_SEGMENT_REGISTER_0 { Attributes: 0x9b },
    };
    registers.0[2].Reg64 = 2;
    registers.0[3].Reg64 = 0x20;
    let mut exit = Aligned(WHV_RUN_VP_EXIT_CONTEXT::default());
    let mut answer = Aligned(WHV_REGISTER_VALUE::default());
    unsafe {
        check(
            "WHvSetVirtualProcessorRegisters",
            (api.set_regs)(
                partition,
                0,
                names.as_ptr(),
                names.len() as u32,
                registers.0.as_ptr(),
            ),
        )?;
        check(
            "WHvRunVirtualProcessor",
            (api.run_vp)(
                partition,
                0,
                (&raw mut exit.0).cast(),
                size_of::<WHV_RUN_VP_EXIT_CONTEXT>() as u32,
            ),
        )?;
        if exit.0.ExitReason != WHvRunVpExitReasonX64Halt {
            return Err(format!(
                "Expected a guest HLT, got exit reason {:#x}.",
                exit.0.ExitReason
            ));
        }
        check(
            "WHvGetVirtualProcessorRegisters",
            (api.get_regs)(partition, 0, &WHvX64RegisterRax, 1, &mut answer.0),
        )?;
        let ax = answer.0.Reg16;
        if ax != 0x4353 {
            return Err(format!(
                "Guest arithmetic failed: expected AX=0x4353, got {ax:#06x}."
            ));
        }
    }
    Ok(())
}
