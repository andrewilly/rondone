//! Console plumbing for the release build on Windows.
//!
//! Release builds use the GUI subsystem, so double-clicking `rondone.exe` does
//! not open a console window. CLI modes (`--help`, `--version`, `--smoke`, …)
//! still need somewhere to write: this attaches to the parent console when
//! there is one, and otherwise points stdout/stderr at `NUL` so printing never
//! fails.

#[cfg(all(windows, not(debug_assertions)))]
pub fn ensure_stdio() {
    use windows_sys::Win32::Foundation::{
        GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Console::{
        AttachConsole, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };

    unsafe {
        let attached = AttachConsole(ATTACH_PARENT_PROCESS) != 0;
        let device: Vec<u16> = if attached {
            "CONOUT$\0".encode_utf16().collect()
        } else {
            "NUL\0".encode_utf16().collect()
        };
        let handle: HANDLE = CreateFileW(
            device.as_ptr(),
            GENERIC_WRITE | GENERIC_READ,
            FILE_SHARE_WRITE | FILE_SHARE_READ,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            0,
        );
        if handle != INVALID_HANDLE_VALUE {
            SetStdHandle(STD_OUTPUT_HANDLE, handle);
            SetStdHandle(STD_ERROR_HANDLE, handle);
        }
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
pub fn ensure_stdio() {}
