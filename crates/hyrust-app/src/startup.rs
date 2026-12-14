//! Starting Hyrust when the user signs in to Windows: a value under the
//! user's own `Run` key (no administrator needed), naming this program.
//! With it the app opens at sign-in, and the server it hosts starts with
//! it; "in the tray" adds `--tray`, which keeps the window hidden while
//! the server runs (see `main`).
//!
//! The installer can make a shortcut in the Startup folder for the same
//! thing; it counts as on here, and is replaced by the `Run` value (or
//! removed, turning it off) so Hyrust never starts twice.

/// Whether this platform can start Hyrust at sign-in from the app.
pub const HAS_STARTUP: bool = cfg!(windows);

/// How Hyrust starts at sign-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Startup {
    pub on: bool,
    /// In the tray, the window hidden.
    pub tray: bool,
}

#[cfg(windows)]
mod imp {
    use super::Startup;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Hyrust";
    const NOT_FOUND: u32 = 2;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn read(key: &str, name: &str) -> Option<String> {
        let (k, n) = (wide(key), wide(name));
        let mut buf = vec![0u16; 2048];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: the strings are NUL-terminated, and `bytes` is the size in
        // bytes of `buf`, which the call writes no further than.
        let err = unsafe { RegGetValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut bytes) };
        if err != 0 {
            return None;
        }
        let len = (bytes as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..len]);
        Some(s.trim_end_matches('\0').to_string())
    }

    pub(super) fn write(key: &str, name: &str, value: &str) -> Result<(), String> {
        let (k, n, v) = (wide(key), wide(name), wide(value));
        // SAFETY: NUL-terminated strings; the data is `v`, its length in bytes.
        let err = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr(), REG_SZ, v.as_ptr().cast(), (v.len() * 2) as u32) };
        if err == 0 { Ok(()) } else { Err(format!("Windows would not save the start-up entry (error {err})")) }
    }

    pub(super) fn remove(key: &str, name: &str) -> Result<(), String> {
        let (k, n) = (wide(key), wide(name));
        // SAFETY: NUL-terminated strings.
        let err = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, k.as_ptr(), n.as_ptr()) };
        if err == 0 || err == NOT_FOUND { Ok(()) } else { Err(format!("Windows would not remove the start-up entry (error {err})")) }
    }

    /// The installer's shortcut in the user's Startup folder.
    fn installer_shortcut() -> Option<PathBuf> {
        let roaming = std::env::var_os("APPDATA")?;
        Some(PathBuf::from(roaming).join(r"Microsoft\Windows\Start Menu\Programs\Startup\Hyrust.lnk"))
    }

    fn command(tray: bool, data: Option<&Path>) -> Result<String, String> {
        let exe = std::env::current_exe().map_err(|e| format!("where this program is: {e}"))?;
        let mut cmd = format!("\"{}\"", exe.display());
        if let Some(d) = data {
            cmd.push_str(&format!(" --data-dir \"{}\"", d.display()));
        }
        if tray {
            cmd.push_str(" --tray");
        }
        Ok(cmd)
    }

    static KNOWN: Mutex<Option<Startup>> = Mutex::new(None);

    pub fn state() -> Startup {
        let mut known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
        *known.get_or_insert_with(|| match read(RUN, NAME) {
            Some(cmd) => Startup { on: true, tray: cmd.contains("--tray") },
            None => Startup { on: installer_shortcut().is_some_and(|p| p.is_file()), tray: true },
        })
    }

    pub fn set(want: Startup, data: Option<&Path>) -> Result<(), String> {
        let out = if want.on { write(RUN, NAME, &command(want.tray, data)?) } else { remove(RUN, NAME) };
        if out.is_ok()
            && let Some(lnk) = installer_shortcut().filter(|p| p.is_file())
        {
            std::fs::remove_file(&lnk).map_err(|e| format!("the installer's start-up shortcut ({}) could not be removed: {e}", lnk.display()))?;
        }
        *KNOWN.lock().unwrap_or_else(|p| p.into_inner()) = None;
        out
    }
}

#[cfg(windows)]
pub use imp::{set, state};

#[cfg(not(windows))]
pub fn state() -> Startup {
    Startup::default()
}

#[cfg(not(windows))]
pub fn set(_want: Startup, _data: Option<&std::path::Path>) -> Result<(), String> {
    Err("starting at sign-in is set by the system here".into())
}

#[cfg(all(test, windows))]
mod tests {
    use super::imp::{read, remove, write};

    /// Writes, reads and removes a value under a key of the test's own,
    /// never the real `Run` key, and removes the key afterwards.
    #[test]
    fn a_value_is_written_read_and_removed() {
        let key = format!(r"Software\Hyrust-test-startup-{}", std::process::id());
        write(&key, "Hyrust", "\"C:\\x y\\hyrust-app.exe\" --tray").unwrap();
        assert_eq!(read(&key, "Hyrust").as_deref(), Some("\"C:\\x y\\hyrust-app.exe\" --tray"));
        remove(&key, "Hyrust").unwrap();
        assert_eq!(read(&key, "Hyrust"), None);
        remove(&key, "Hyrust").unwrap();
        let k: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a NUL-terminated key name under the user's own hive.
        assert_eq!(unsafe { windows_sys::Win32::System::Registry::RegDeleteKeyW(windows_sys::Win32::System::Registry::HKEY_CURRENT_USER, k.as_ptr()) }, 0);
    }
}

static FAILED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The start-at-sign-in choices, under the server's own "start it when the
/// app opens": turning it on turns that on too, since the point is the
/// server running. Gives whether the app's settings changed (to be saved).
pub fn controls(ui: &mut eframe::egui::Ui, on_start: &mut bool, data: &std::path::Path) -> bool {
    if !HAS_STARTUP {
        return false;
    }
    let now = state();
    let mut want = now;
    let mut changed = false;
    if crate::kit::checkbox(ui, &mut want.on, "Start Hyrust and the server when I sign in to Windows").changed() && want.on && !*on_start {
        *on_start = true;
        changed = true;
    }
    if want.on && crate::tray::HAS_TRAY {
        ui.horizontal(|ui| {
            ui.add_space(26.0);
            crate::kit::checkbox(ui, &mut want.tray, "in the tray, with the window hidden");
        });
    }
    if want != now {
        // a data folder other than the usual one goes with the command
        let own = (data != crate::config::usual_data_dir()).then_some(data);
        *FAILED.lock().unwrap_or_else(|p| p.into_inner()) = set(want, own).err();
    }
    if let Some(e) = FAILED.lock().unwrap_or_else(|p| p.into_inner()).clone() {
        crate::kit::connect::error(ui, &e);
    }
    changed
}
