//! Gives hyrust-desktop.exe its icon on Windows (Explorer, the taskbar, the
//! shortcuts the installer makes). The icon is `packaging/windows/hyrust.ico`,
//! the app's logo. A Windows program carries its icon as a resource; the
//! usual way to make one is the SDK's resource compiler, but the compiled
//! form (.res) is simple, so it is written here and handed to the linker,
//! which takes .res files as they are. No tool or crate is needed.

use std::path::PathBuf;

const ICO: &str = "../../packaging/windows/hyrust.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICO}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // MSVC's linker reads .res; the GNU one wants an object from windres.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=hyrust-desktop has no icon on this target (only the MSVC linker takes a .res file)");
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
