//! Works out the version this build calls itself: the release line from
//! Cargo.toml (major.minor) and, as the last number, the day of the commit
//! it was built from (20261206). So the version moves with the code by
//! itself. Built without git (from an archive, in the Docker image) it is
//! the version in Cargo.toml as written.

use std::process::Command;

fn main() {
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into());
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git").args(args).current_dir(&dir).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    let day = git(&["-c", "safe.directory=*", "log", "-1", "--format=%cd", "--date=format-local:%Y%m%d"])
        .filter(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit()));
    let version = match (day, pkg.rsplit_once('.')) {
        (Some(day), Some((line, _))) => format!("{line}.{day}"),
        _ => pkg,
    };
    println!("cargo:rustc-env=HYRUST_VERSION={version}");
    println!("cargo:rerun-if-changed=build.rs");
    // A new commit (or a checkout) rewrites these.
    if let Some(top) = git(&["-c", "safe.directory=*", "rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={top}/HEAD");
        println!("cargo:rerun-if-changed={top}/logs/HEAD");
    }
}
