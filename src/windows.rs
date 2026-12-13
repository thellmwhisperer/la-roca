//! Windows inherits access control from the user's profile directory.
//! Unix mode bits are only meaningful on Unix. Never clear a Windows
//! read-only attribute to emulate chmod.
pub mod net {
    pub use uds_windows::{UnixListener, UnixStream};
}
pub mod process {
    pub trait CommandExt {
        fn process_group(&mut self, group: i32) -> &mut Self;
    }
    impl CommandExt for std::process::Command {
        fn process_group(&mut self, _: i32) -> &mut Self {
            std::os::windows::process::CommandExt::creation_flags(self, 0x208)
        }
    }
}
pub mod fs {
    use std::fs::{DirBuilder, Metadata, OpenOptions, Permissions};
    use std::os::windows::fs::MetadataExt as Win;
    pub trait DirBuilderExt {
        fn mode(&mut self, mode: u32) -> &mut Self;
    }
    impl DirBuilderExt for DirBuilder {
        fn mode(&mut self, _: u32) -> &mut Self {
            self
        }
    }
    pub trait OpenOptionsExt {
        fn mode(&mut self, mode: u32) -> &mut Self;
        fn custom_flags(&mut self, flags: i32) -> &mut Self;
    }
    impl OpenOptionsExt for OpenOptions {
        fn mode(&mut self, _: u32) -> &mut Self {
            self
        }
        fn custom_flags(&mut self, flags: i32) -> &mut Self {
            std::os::windows::fs::OpenOptionsExt::custom_flags(self, flags as u32)
        }
    }
    pub trait PermissionsExt {
        fn mode(&self) -> u32;
    }
    impl PermissionsExt for Permissions {
        fn mode(&self) -> u32 {
            if self.readonly() { 0o500 } else { 0o700 }
        }
    }
    pub trait MetadataExt {
        fn dev(&self) -> u64;
        fn ino(&self) -> u64;
        fn size(&self) -> u64;
        fn mtime(&self) -> i64;
        fn mtime_nsec(&self) -> i64;
        fn ctime(&self) -> i64;
        fn ctime_nsec(&self) -> i64;
        fn mode(&self) -> u32;
    }
    impl MetadataExt for Metadata {
        fn dev(&self) -> u64 {
            self.file_attributes() as u64
        }
        fn ino(&self) -> u64 {
            self.creation_time()
        }
        fn size(&self) -> u64 {
            self.len()
        }
        fn mtime(&self) -> i64 {
            (self.last_write_time() / 10_000_000) as i64 - 11644473600
        }
        fn mtime_nsec(&self) -> i64 {
            (self.last_write_time() % 10_000_000) as i64 * 100
        }
        fn ctime(&self) -> i64 {
            (self.creation_time() / 10_000_000) as i64 - 11644473600
        }
        fn ctime_nsec(&self) -> i64 {
            (self.creation_time() % 10_000_000) as i64 * 100
        }
        fn mode(&self) -> u32 {
            self.permissions().mode()
        }
    }
    pub trait FileTypeExt {
        fn is_socket(&self) -> bool;
    }
    impl FileTypeExt for Metadata {
        fn is_socket(&self) -> bool {
            // AF_UNIX endpoints are reparse points. Reject links and directories.
            self.file_attributes() & 0x400 != 0 && !self.is_symlink() && !self.is_dir()
        }
    }
}
pub fn process_start(pid: i32) -> Option<String> {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::Threading::*,
    };
    // SAFETY: All output pointers refer to writable FILETIME values.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
        if h.is_null() {
            return None;
        }
        let mut creation = FILETIME::default();
        let ok = GetProcessTimes(
            h,
            &mut creation,
            &mut FILETIME::default(),
            &mut FILETIME::default(),
            &mut FILETIME::default(),
        );
        CloseHandle(h);
        (ok != 0).then(|| format!("{}:{}", creation.dwHighDateTime, creation.dwLowDateTime))
    }
}
pub fn parent(pid: i32) -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::*,
    };
    // SAFETY: The enumeration buffer declares its actual size.
    unsafe {
        let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if h == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(h, &mut e);
        while ok != 0 && e.th32ProcessID != std::process::id() {
            ok = Process32NextW(h, &mut e);
        }
        CloseHandle(h);
        ok != 0 && e.th32ParentProcessID == pid as u32
    }
}
pub fn stop_parent(pid: i32) {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
    // SAFETY: Recheck the relationship after acquiring a stable handle.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid as u32);
        if !h.is_null() {
            if parent(pid) {
                TerminateProcess(h, 1);
            }
            CloseHandle(h);
        }
    }
}
