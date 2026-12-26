// Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
//
// SPDX-License-Identifier: Apache-2.0
//
// Swedish Embedded AB implements solutions for software that keeps large
// records without filling the machine it runs on, for its clients. If your
// team needs expertise in bounded local storage then you can procure our
// services by sending an email to info@swedishembedded.com.
//! How much room the file system a path is on has: the one place that asks
//! the system, for a usage report and for a writer that must leave some free.

use std::io;
use std::path::Path;

/// The room of one file system, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpace {
    pub total: u64,
    /// Not in use, what is reserved for the administrator included.
    pub free: u64,
    /// What this user can still write.
    pub available: u64,
}

/// The room of the file system `path` is on.
///
/// # Errors
/// `path` does not exist, or the system does not say.
#[cfg(unix)]
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: `path` is a NUL-terminated string that outlives the call, and
    // `stat` is writable memory of the size the call fills.
    let status = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call succeeded, so it filled the structure.
    let stat = unsafe { stat.assume_init() };
    // The field widths differ between targets.
    #[allow(clippy::unnecessary_cast)]
    let bytes = |blocks| (blocks as u64).saturating_mul(stat.f_frsize as u64);
    Ok(DiskSpace {
        total: bytes(stat.f_blocks),
        free: bytes(stat.f_bfree),
        available: bytes(stat.f_bavail),
    })
}

/// The room of the file system `path`, a directory, is on.
///
/// # Errors
/// `path` does not exist, or the system does not say.
#[cfg(windows)]
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    use std::os::windows::ffi::OsStrExt as _;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let (mut available, mut total, mut free) = (0, 0, 0);
    // SAFETY: `path` is a NUL-terminated wide string and the three numbers
    // are writable; all outlive the call.
    let done = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut available, &mut total, &mut free) };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(DiskSpace {
        total,
        free,
        available,
    })
}

/// No file system to ask.
///
/// # Errors
/// Always.
#[cfg(not(any(unix, windows)))]
pub fn disk_space(_path: &Path) -> io::Result<DiskSpace> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_room_is_that_of_the_file_system_the_path_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let space = disk_space(dir.path()).unwrap();
        assert!(space.total > 0);
        assert!(space.available <= space.free && space.free <= space.total);
        assert!(disk_space(&dir.path().join("missing")).is_err());
    }
}
