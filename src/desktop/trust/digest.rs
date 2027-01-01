use std::{io::Read, ptr};

use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash,
    BCryptFinishHash, BCryptHashData,
};

struct Hash(BCRYPT_HASH_HANDLE);

impl Drop for Hash {
    fn drop(&mut self) {
        // Owned CNG handle returned by BCryptCreateHash.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

pub(super) fn sha256(mut input: impl Read) -> Result<[u8; 32], String> {
    let mut raw = ptr::null_mut();
    // The SHA-256 pseudohandle is supplied by Windows. CNG allocates the object.
    let status = unsafe {
        BCryptCreateHash(
            BCRYPT_SHA256_ALG_HANDLE,
            &mut raw,
            ptr::null_mut(),
            0,
            ptr::null(),
            0,
            0,
        )
    };
    if status < 0 {
        return Err(format!("Windows could not start SHA-256 ({status:#x})."));
    }
    let hash = Hash(raw);
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let size = input
            .read(&mut chunk)
            .map_err(|e| format!("Cannot read package for SHA-256 ({e})."))?;
        if size == 0 {
            break;
        }
        // The initialized prefix remains valid for this synchronous call.
        let status = unsafe { BCryptHashData(hash.0, chunk.as_ptr(), size as u32, 0) };
        if status < 0 {
            return Err(format!("Windows SHA-256 update failed ({status:#x})."));
        }
    }
    let mut digest = [0; 32];
    // SHA-256 has exactly a 32-byte output.
    let status = unsafe { BCryptFinishHash(hash.0, digest.as_mut_ptr(), 32, 0) };
    if status < 0 {
        return Err(format!(
            "Windows SHA-256 finalization failed ({status:#x})."
        ));
    }
    Ok(digest)
}
