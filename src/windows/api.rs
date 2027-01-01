use std::ffi::c_void;

use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use windows_sys::Win32::System::Hypervisor::{WHV_PARTITION_HANDLE, WHV_REGISTER_VALUE};

type Handle = WHV_PARTITION_HANDLE;
type Hr = i32;
type Capability = unsafe extern "system" fn(i32, *mut c_void, u32, *mut u32) -> Hr;
type Create = unsafe extern "system" fn(*mut Handle) -> Hr;
type PartitionOp = unsafe extern "system" fn(Handle) -> Hr;
type Property = unsafe extern "system" fn(Handle, i32, *const c_void, u32) -> Hr;
type Map = unsafe extern "system" fn(Handle, *const c_void, u64, u64, i32) -> Hr;
type CreateVp = unsafe extern "system" fn(Handle, u32, u32) -> Hr;
type SetRegs =
    unsafe extern "system" fn(Handle, u32, *const i32, u32, *const WHV_REGISTER_VALUE) -> Hr;
type GetRegs =
    unsafe extern "system" fn(Handle, u32, *const i32, u32, *mut WHV_REGISTER_VALUE) -> Hr;
type RunVp = unsafe extern "system" fn(Handle, u32, *mut c_void, u32) -> Hr;

pub(super) struct Api {
    pub capability: Capability,
    pub create: Create,
    pub delete: PartitionOp,
    pub setup: PartitionOp,
    pub property: Property,
    pub map: Map,
    pub create_vp: CreateVp,
    pub set_regs: SetRegs,
    pub get_regs: GetRegs,
    pub run_vp: RunVp,
    _library: Library,
}

impl Api {
    pub fn load() -> Result<Self, String> {
        // Pin the system DLL for the full lifetime of every resolved function pointer.
        unsafe {
            let dll = Library::load_with_flags("WinHvPlatform.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(|e| format!("Windows Hypervisor Platform is unavailable: {e}"))?;
            Ok(Self {
                capability: symbol(&dll, b"WHvGetCapability\0")?,
                create: symbol(&dll, b"WHvCreatePartition\0")?,
                delete: symbol(&dll, b"WHvDeletePartition\0")?,
                setup: symbol(&dll, b"WHvSetupPartition\0")?,
                property: symbol(&dll, b"WHvSetPartitionProperty\0")?,
                map: symbol(&dll, b"WHvMapGpaRange\0")?,
                create_vp: symbol(&dll, b"WHvCreateVirtualProcessor\0")?,
                set_regs: symbol(&dll, b"WHvSetVirtualProcessorRegisters\0")?,
                get_regs: symbol(&dll, b"WHvGetVirtualProcessorRegisters\0")?,
                run_vp: symbol(&dll, b"WHvRunVirtualProcessor\0")?,
                _library: dll,
            })
        }
    }
}

// Each caller specifies the corresponding WinHvPlatform.h function signature.
unsafe fn symbol<T: Copy>(dll: &Library, name: &[u8]) -> Result<T, String> {
    unsafe { dll.get::<T>(name) }
        .map(|symbol| *symbol)
        .map_err(|e| {
            format!(
                "Cannot resolve {}: {e}",
                String::from_utf8_lossy(&name[..name.len() - 1])
            )
        })
}

pub(super) fn check(operation: &str, result: Hr) -> Result<(), String> {
    if result < 0 {
        Err(format!(
            "{operation} failed (HRESULT 0x{:08X})",
            result as u32
        ))
    } else {
        Ok(())
    }
}
