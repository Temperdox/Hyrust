//! Gives hyrust-app.exe the app's icon on Windows (Explorer, the taskbar,
//! the installer's shortcuts), as hyrust-desktop's build script did: the
//! compiled resource form (.res) of `packaging/windows/hyrust.ico`, written
//! here and handed to the MSVC linker. No tool or crate is needed.
//!
//! With the `video` feature: put FFmpeg's DLLs beside the program, so it
//! starts from the build folder as it will from an installed one.

use std::path::{Path, PathBuf};

/// The libraries the player uses (`src/video.rs`); the rest of an FFmpeg
/// build (devices, filters, the programs) is not needed.
const NEEDED: [&str; 5] = ["avcodec", "avformat", "avutil", "swresample", "swscale"];

const ICO: &str = "../../packaging/windows/hyrust.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    icon();
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    if std::env::var_os("CARGO_FEATURE_VIDEO").is_none() {
        return;
    }
    let Some(ffmpeg) = std::env::var_os("FFMPEG_DIR").map(PathBuf::from) else { return };
    // OUT_DIR is target/<profile>/build/<crate>-<hash>/out
    let Some(beside) = std::env::var_os("OUT_DIR").map(PathBuf::from).and_then(|out| out.ancestors().nth(3).map(Path::to_path_buf)) else { return };
    let Ok(entries) = std::fs::read_dir(ffmpeg.join("bin")) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.ends_with(".dll") || !NEEDED.iter().any(|lib| name.starts_with(lib)) {
            continue;
        }
        let to = beside.join(&name);
        let same = match (entry.metadata(), std::fs::metadata(&to)) {
            (Ok(a), Ok(b)) => a.len() == b.len(),
            _ => false,
        };
        if !same && let Err(e) = std::fs::copy(entry.path(), &to) {
            println!("cargo:warning=could not copy {name} beside the program: {e}");
        }
    }
}

fn icon() {
    println!("cargo:rerun-if-changed={ICO}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // MSVC's linker reads .res; the GNU one wants an object from windres.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=hyrust-app has no icon on this target (only the MSVC linker takes a .res file)");
        return;
    }
    let ico = std::fs::read(ICO).expect("packaging/windows/hyrust.ico");
    let res = res_from_ico(&ico).expect("packaging/windows/hyrust.ico is a valid icon file");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("hyrust-icon.res");
    std::fs::write(&out, res).expect("writing the icon resource");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// One resource: a 32-byte header naming its type and id by number, then
/// the data, padded to a multiple of four bytes.
fn entry(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&32u32.to_le_bytes());
    for v in [0xFFFF, kind, 0xFFFF, id] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // data version
    out.extend_from_slice(&flags.to_le_bytes()); // memory flags
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // language: US English
    out.extend_from_slice(&0u32.to_le_bytes()); // version
    out.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

/// An .ico file as a compiled resource file: each picture as an RT_ICON,
/// and one RT_GROUP_ICON listing them (the .ico's own directory, with each
/// picture's file offset replaced by its resource id).
fn res_from_ico(ico: &[u8]) -> Option<Vec<u8>> {
    if u16_at(ico, 0)? != 0 || u16_at(ico, 2)? != 1 {
        return None;
    }
    let count = u16_at(ico, 4)? as usize;
    if count == 0 {
        return None;
    }
    let mut out = Vec::new();
    entry(&mut out, 0, 0, 0, &[]); // every .res file opens with an empty entry
    let mut group = Vec::with_capacity(6 + 14 * count);
    group.extend_from_slice(&ico[0..6]);
    for i in 0..count {
        let at = 6 + 16 * i;
        let dir = ico.get(at..at + 16)?;
        let size = u32_at(ico, at + 8)? as usize;
        let offset = u32_at(ico, at + 12)? as usize;
        let id = (i + 1) as u16;
        entry(&mut out, RT_ICON, id, 0x1010, ico.get(offset..offset + size)?);
        group.extend_from_slice(&dir[0..12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut out, RT_GROUP_ICON, 1, 0x1030, &group);
    Some(out)
}
