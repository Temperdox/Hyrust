//! Choosing files of this computer with the operating system's own
//! dialog: on Windows the Explorer one, called directly (`GetOpenFileNameW`
//! of comdlg32, through `windows-sys`, which the app already has for the
//! Credential Manager). No crate of its own.
//!
//! The call does not return until the dialog is closed, so it is made on
//! a thread of its own, never the one that draws.

use std::path::PathBuf;

/// Whether this build can open a dialog. Without one, files are dropped
/// on the window.
pub const AVAILABLE: bool = cfg!(windows);

/// The window the dialog should belong to: ours, when it is the one in
/// front (as it is when its button has just been pressed), and otherwise
/// none (0). Ask on the drawing thread, and hand the answer to [`files`].
///
/// Never another program's window. A dialog disables its owner while it
/// is open; a scripted run on 2026-12-08 pressed the button while the
/// owner's Discord was in front, the dialog took Discord as its owner,
/// and when the run ended with the dialog still open Discord was left
/// disabled (every click on it only beeped) until it was enabled again
/// by hand.
pub fn owner() -> isize {
    imp::owner()
}

/// Ask for any number of files. Empty when none was chosen; `Err` says
/// why the dialog could not be shown.
pub fn files(owner: isize, title: &str) -> Result<Vec<PathBuf>, String> {
    imp::open(owner, title, "All files\0*.*\0\0", true)
}

/// Ask for any number of pictures. Empty when none was chosen.
pub fn pictures(owner: isize, title: &str) -> Result<Vec<PathBuf>, String> {
    const KINDS: &str = "*.png;*.jpg;*.jpeg;*.webp;*.gif;*.bmp;*.avif";
    imp::open(owner, title, &format!("Pictures\0{KINDS}\0All files\0*.*\0\0"), true)
}

/// Ask for one file of a kind (`kind` names it, `pattern` is what its
/// names look like, as `*.json`). None when none was chosen.
pub fn one(owner: isize, title: &str, kind: &str, pattern: &str) -> Result<Option<PathBuf>, String> {
    Ok(imp::open(owner, title, &format!("{kind}\0{pattern}\0All files\0*.*\0\0"), false)?.into_iter().next())
}

/// Ask for one game archive (`.zip`, `.7z`, `.rar`). None when none was chosen.
pub fn archive(owner: isize, title: &str) -> Result<Option<PathBuf>, String> {
    one(owner, title, "Game archives (*.zip;*.7z;*.rar)", "*.zip;*.7z;*.rar")
}

/// Ask for one folder using the native Explorer folder dialog. None when cancelled.
pub fn folder(owner: isize, title: &str) -> Result<Option<PathBuf>, String> {
    imp::folder(owner, title)
}

/// Ask where to save a file, offering `name`. The dialog asks before an
/// existing file is replaced. None when it was closed without choosing.
pub fn save(owner: isize, title: &str, name: &str, kind: &str, pattern: &str) -> Result<Option<PathBuf>, String> {
    imp::save(owner, title, name, &format!("{kind}\0{pattern}\0All files\0*.*\0\0"))
}

/// What the dialog leaves in its buffer: one whole path, or a folder
/// followed by the names chosen in it, each ended by a zero and the list
/// by another.
fn parse(buffer: &[u16]) -> Vec<PathBuf> {
    let mut parts = Vec::new();
    for part in buffer.split(|c| *c == 0) {
        if part.is_empty() {
            break;
        }
        parts.push(String::from_utf16_lossy(part));
    }
    match parts.len() {
        0 => Vec::new(),
        1 => vec![PathBuf::from(&parts[0])],
        _ => {
            let folder = PathBuf::from(&parts[0]);
            parts[1..].iter().map(|name| folder.join(name)).collect()
        }
    }
}

#[cfg(windows)]
mod imp {
    use std::path::PathBuf;

    use windows_sys::Win32::UI::Controls::Dialogs::{
        CommDlgExtendedError, GetOpenFileNameW, GetSaveFileNameW, OFN_ALLOWMULTISELECT, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    /// Room for the chosen names, in UTF-16 units: some thousands of files.
    const ROOM: usize = 1 << 18;

    pub fn owner() -> isize {
        // SAFETY: the first takes nothing and returns a handle or null;
        // the second is given that handle and a place for one integer.
        unsafe {
            let front = GetForegroundWindow();
            let mut process = 0u32;
            if front.is_null() || GetWindowThreadProcessId(front, &mut process) == 0 || process != std::process::id() {
                return 0;
            }
            front as isize
        }
    }

    /// `filter`: pairs of a name and its pattern, each ended by a zero,
    /// the list by another.
    pub fn open(owner: isize, title: &str, filter: &str, many: bool) -> Result<Vec<PathBuf>, String> {
        let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let filter: Vec<u16> = filter.encode_utf16().collect();
        let mut buffer = vec![0u16; ROOM];
        // SAFETY: a struct of integers and pointers, for which all zeros is valid.
        let mut ask: OPENFILENAMEW = unsafe { std::mem::zeroed() };
        ask.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ask.hwndOwner = owner as _;
        ask.lpstrFilter = filter.as_ptr();
        ask.lpstrFile = buffer.as_mut_ptr();
        ask.nMaxFile = ROOM as u32;
        ask.lpstrTitle = title.as_ptr();
        // the Explorer dialog; the app's working folder is left as it was
        ask.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | if many { OFN_ALLOWMULTISELECT } else { 0 };
        // SAFETY: every pointer in `ask` is to a buffer that lives until
        // the call returns; the strings end in a zero and `nMaxFile` is
        // the buffer's length.
        let chosen = unsafe { GetOpenFileNameW(&mut ask) } != 0;
        if chosen {
            return Ok(super::parse(&buffer));
        }
        // SAFETY: takes nothing; zero means the dialog was only closed.
        match unsafe { CommDlgExtendedError() } {
            0 => Ok(Vec::new()),
            // FNERR_BUFFERTOOSMALL
            0x3003 => Err("too many files were chosen at once; choose fewer, or drop them on the window".to_string()),
            code => Err(format!("Windows could not show the file dialog (error {code:#x})")),
        }
    }

    pub fn save(owner: isize, title: &str, name: &str, filter: &str) -> Result<Option<PathBuf>, String> {
        let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let filter: Vec<u16> = filter.encode_utf16().collect();
        // the name offered, with room after it for the path chosen
        let mut buffer: Vec<u16> = name.encode_utf16().filter(|c| *c != 0).take(200).collect();
        buffer.resize(1 << 12, 0);
        // SAFETY: a struct of integers and pointers, for which all zeros is valid.
        let mut ask: OPENFILENAMEW = unsafe { std::mem::zeroed() };
        ask.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ask.hwndOwner = owner as _;
        ask.lpstrFilter = filter.as_ptr();
        ask.lpstrFile = buffer.as_mut_ptr();
        ask.nMaxFile = buffer.len() as u32;
        ask.lpstrTitle = title.as_ptr();
        ask.Flags = OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
        // SAFETY: as in `open`: every pointer is to a buffer that lives
        // until the call returns, ended by a zero, and `nMaxFile` is the
        // buffer's length.
        if unsafe { GetSaveFileNameW(&mut ask) } != 0 {
            return Ok(super::parse(&buffer).into_iter().next());
        }
        // SAFETY: takes nothing; zero means the dialog was only closed.
        match unsafe { CommDlgExtendedError() } {
            0 => Ok(None),
            code => Err(format!("Windows could not show the file dialog (error {code:#x})")),
        }
    }

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut core::ffi::c_void, coinit: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            outer: *mut core::ffi::c_void,
            clsctx: u32,
            riid: *const Guid,
            ppv: *mut *mut core::ffi::c_void,
        ) -> i32;
        fn CoTaskMemFree(pv: *mut core::ffi::c_void);
    }

    /// Native Windows Explorer folder picker via COM `IFileOpenDialog` (`FOS_PICKFOLDERS`).
    pub fn folder(owner: isize, title: &str) -> Result<Option<PathBuf>, String> {
        const COINIT_APARTMENTTHREADED: u32 = 0x2;
        const COINIT_DISABLE_OLE1DDE: u32 = 0x4;
        const CLSCTX_INPROC_SERVER: u32 = 0x1;
        const FOS_NOCHANGEDIR: u32 = 0x0000_0008;
        const FOS_PICKFOLDERS: u32 = 0x0000_0020;
        const FOS_FORCEFILESYSTEM: u32 = 0x0000_0040;
        const FOS_PATHMUSTEXIST: u32 = 0x0000_0800;
        const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
        const HRESULT_CANCELLED: i32 = 0x8007_04C7u32 as i32;
        const RPC_E_CHANGED_MODE: i32 = 0x8001_0106u32 as i32;

        // CLSID_FileOpenDialog {DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}
        const CLSID_FILE_OPEN_DIALOG: Guid = Guid {
            data1: 0xDC1C_5A9C,
            data2: 0xE88A,
            data3: 0x4DDE,
            data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
        };
        // IID_IFileDialog {42F85136-DB7E-439C-85F1-E4075D135FC8}
        const IID_IFILE_DIALOG: Guid = Guid {
            data1: 0x42F8_5136,
            data2: 0xDB7E,
            data3: 0x439C,
            data4: [0x85, 0xF1, 0xE4, 0x07, 0x5D, 0x13, 0x5F, 0xC8],
        };

        type ReleaseFn = unsafe extern "system" fn(*mut core::ffi::c_void) -> u32;
        type ShowFn = unsafe extern "system" fn(*mut core::ffi::c_void, *mut core::ffi::c_void) -> i32;
        type SetOptionsFn = unsafe extern "system" fn(*mut core::ffi::c_void, u32) -> i32;
        type GetOptionsFn = unsafe extern "system" fn(*mut core::ffi::c_void, *mut u32) -> i32;
        type SetTitleFn = unsafe extern "system" fn(*mut core::ffi::c_void, *const u16) -> i32;
        type GetResultFn = unsafe extern "system" fn(*mut core::ffi::c_void, *mut *mut core::ffi::c_void) -> i32;
        type GetDisplayNameFn = unsafe extern "system" fn(*mut core::ffi::c_void, u32, *mut *mut u16) -> i32;

        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }
        struct ComPtr(*mut core::ffi::c_void);
        impl Drop for ComPtr {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe {
                        let vtable = *(self.0 as *const *const usize);
                        let release: ReleaseFn = std::mem::transmute(*vtable.add(2));
                        release(self.0);
                    }
                }
            }
        }

        // SAFETY: COM calls follow the standard IFileDialog / IShellItem vtable layout
        // on Windows, and every interface pointer is released via RAII on scope exit.
        unsafe {
            let init_hr = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let _com = if init_hr >= 0 {
                ComGuard(true)
            } else if init_hr == RPC_E_CHANGED_MODE {
                ComGuard(false)
            } else {
                return Err(format!("Windows could not start the folder dialog (COM error {init_hr:#x})"));
            };
            let mut raw_dialog: *mut core::ffi::c_void = std::ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_FILE_OPEN_DIALOG,
                std::ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IFILE_DIALOG,
                &mut raw_dialog,
            );
            if hr < 0 || raw_dialog.is_null() {
                return Err(format!("Windows could not create the folder dialog (error {hr:#x})"));
            }
            let dialog = ComPtr(raw_dialog);
            let vtable = *(dialog.0 as *const *const usize);

            let get_options: GetOptionsFn = std::mem::transmute(*vtable.add(10));
            let set_options: SetOptionsFn = std::mem::transmute(*vtable.add(9));
            let set_title: SetTitleFn = std::mem::transmute(*vtable.add(17));
            let show: ShowFn = std::mem::transmute(*vtable.add(3));
            let get_result: GetResultFn = std::mem::transmute(*vtable.add(20));

            let mut opts = 0u32;
            let _ = get_options(dialog.0, &mut opts);
            let hr = set_options(dialog.0, opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR);
            if hr < 0 {
                return Err(format!("Windows could not configure the folder dialog (error {hr:#x})"));
            }
            let wide_title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = set_title(dialog.0, wide_title.as_ptr());

            let hr = show(dialog.0, owner as *mut core::ffi::c_void);
            if hr == HRESULT_CANCELLED {
                return Ok(None);
            }
            if hr < 0 {
                return Err(format!("Windows could not show the folder dialog (error {hr:#x})"));
            }
            let mut raw_item: *mut core::ffi::c_void = std::ptr::null_mut();
            let hr = get_result(dialog.0, &mut raw_item);
            if hr < 0 || raw_item.is_null() {
                return Ok(None);
            }
            let item = ComPtr(raw_item);
            let item_vtable = *(item.0 as *const *const usize);
            let get_name: GetDisplayNameFn = std::mem::transmute(*item_vtable.add(5));
            let mut ptr: *mut u16 = std::ptr::null_mut();
            let hr = get_name(item.0, SIGDN_FILESYSPATH, &mut ptr);
            if hr < 0 || ptr.is_null() {
                return Err(format!("Could not read the selected folder path (error {hr:#x})"));
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let path = PathBuf::from(String::from_utf16_lossy(slice));
            CoTaskMemFree(ptr as *mut core::ffi::c_void);
            Ok(Some(path))
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::PathBuf;

    pub fn owner() -> isize {
        0
    }

    pub fn open(_owner: isize, _title: &str, _filter: &str, _many: bool) -> Result<Vec<PathBuf>, String> {
        Err("choosing files is not built for this system yet; drop them on the window".to_string())
    }

    pub fn save(_owner: isize, _title: &str, _name: &str, _filter: &str) -> Result<Option<PathBuf>, String> {
        Err("choosing where to save is not built for this system yet".to_string())
    }

    pub fn folder(_owner: isize, _title: &str) -> Result<Option<PathBuf>, String> {
        Err("choosing folders is not built for this system yet; drop a folder on the window".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        let mut w: Vec<u16> = s.encode_utf16().collect();
        w.resize(w.len() + 8, 0);
        w
    }

    #[test]
    fn one_file_is_a_whole_path() {
        assert_eq!(parse(&wide("C:\\pictures\\one.png\0")), vec![PathBuf::from("C:\\pictures\\one.png")]);
    }

    #[test]
    fn several_files_are_a_folder_and_names() {
        let got = parse(&wide("C:\\pictures\0one.png\0two with spaces.jpg\0"));
        assert_eq!(got, vec![PathBuf::from("C:\\pictures").join("one.png"), PathBuf::from("C:\\pictures").join("two with spaces.jpg")]);
    }

    #[test]
    fn nothing_chosen_is_empty() {
        assert!(parse(&[0u16; 16]).is_empty());
    }
}
