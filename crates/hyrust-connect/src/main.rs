//! Hyrust Connect: an app for somebody who uses a Hyrust that runs
//! elsewhere (a friend's, a server's). One window, with the management app
//! and the booru of the connection in use a click apart, and the saved
//! connections a click apart too. It starts no daemon and holds no library:
//! everything shown is the pages the server itself serves, so it looks and
//! behaves as in a browser.
//!
//! The connections are kept in `connections.toml` in the data folder
//! (`%APPDATA%\Hyrust Connect`), beside what the pages remember (each
//! server's sign-in). Windows only for now: the window is the system
//! webview (WebView2), and the Linux one would need GTK, which is C.

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod config;

#[cfg(windows)]
mod app;

#[cfg(windows)]
fn main() {
    if let Err(e) = app::run() {
        app::fail(&format!("{e:#}"));
        std::process::exit(1);
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Hyrust Connect is for Windows for now. On this system, open the server's address in a browser.");
    std::process::exit(1);
}
