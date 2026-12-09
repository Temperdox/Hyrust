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

/// Ask for one file of a kind (`kind` names it, `pattern` is what its
/// names look like, as `*.json`). None when none was chosen.
pub fn one(owner: isize, title: &str, kind: &str, pattern: &str) -> Result<Option<PathBuf>, String> {
    Ok(imp::open(owner, title, &format!("{kind}\0{pattern}\0All files\0*.*\0\0"), false)?.into_iter().next())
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
