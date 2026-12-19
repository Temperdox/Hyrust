//! Where an RPG Maker game's data is, and its playable copy.
//!
//! Three ways a game comes:
//! - loose: `www/data/*.json` (MV) or `data/*.json` (MZ) beside the program;
//! - nw.js with the game appended: the program is nw.js followed by a zip
//!   of the game. The copy gets nw.js alone (the bytes before the zip) and
//!   the zip's files beside it, which nw.js runs as it finds them;
//! - Enigma Virtual Box: the files are packed inside the program
//!   ([`crate::evb`]). They are read and written out loose into the copy,
//!   but the packed program would still show its own packed files, so
//!   such a copy is not playable until the original program is restored
//!   from the pack (not done yet): the report says so.
//!
//! The original folder is never written to.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::evb;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Layout {
    /// Loose files: the data folder, relative to the game folder.
    Loose { data: String },
    /// nw.js with a zip appended to `program` (relative), the zip starting
    /// at `zip_at`, its data folder `data` inside it.
    NwZip { program: String, zip_at: u64, data: String },
    /// Packed by Enigma Virtual Box into `program`, its data folder `data`
    /// inside the box (relative to the program's folder).
    Enigma { program: String, data: String },
}

impl Layout {
    pub fn said(&self) -> &'static str {
        match self {
            Layout::Loose { .. } => "loose files",
            Layout::NwZip { .. } => "packed in the program (nw.js)",
            Layout::Enigma { .. } => "packed in the program (Enigma Virtual Box)",
        }
    }

    /// Whether the copy made can be played.
    pub fn playable(&self) -> bool {
        !matches!(self, Layout::Enigma { .. })
    }
}

/// What a folder holds, for the game page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    Rpgm(Layout),
    /// RPG Maker XP, VX or VX Ace (an `.rgss*` archive or `Data/*.rvdata*`).
    OlderRpgm,
    /// A program we could not see inside: encrypted, or not RPG Maker.
    Unknown(String),
}

const DATA_DIRS: [&str; 2] = ["www/data", "data"];

/// Look at a game folder.
pub fn look(folder: &Path) -> Found {
    // loose, here or one folder down
    for base in [folder.to_path_buf()].into_iter().chain(subfolders(folder)) {
        for d in DATA_DIRS {
            let dir = base.join(d);
            if dir.join("System.json").is_file() {
                let rel = dir.strip_prefix(folder).unwrap_or(&dir).to_string_lossy().replace('\\', "/");
                return Found::Rpgm(Layout::Loose { data: rel });
            }
        }
    }
    let mut older = false;
    let mut checked = Vec::new();
    for base in [folder.to_path_buf()].into_iter().chain(subfolders(folder)) {
        for e in fs::read_dir(&base).into_iter().flatten().flatten() {
            let p = e.path();
            let name = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if name.ends_with(".rgss3a") || name.ends_with(".rgss2a") || name.ends_with(".rgssad") || name.ends_with(".rvdata2") {
                older = true;
            }
            if name.ends_with(".exe") && !name.starts_with("unins") && p.metadata().is_ok_and(|m| m.len() > 1_000_000) {
                checked.push(p);
            }
        }
    }
    for p in &checked {
        let rel = p.strip_prefix(folder).unwrap_or(p).to_string_lossy().replace('\\', "/");
        if let Ok(Some((zip_at, data))) = appended_zip(p) {
            return Found::Rpgm(Layout::NwZip { program: rel, zip_at, data });
        }
        if let Ok(bytes) = fs::read(p)
            && let Ok(files) = evb::files(&bytes)
        {
            for d in DATA_DIRS {
                let key = format!("%default folder%/{d}/system.json");
                if files.contains_key(&key) {
                    return Found::Rpgm(Layout::Enigma { program: rel, data: d.to_string() });
                }
            }
        }
    }
    if older {
        return Found::OlderRpgm;
    }
    Found::Unknown(if checked.is_empty() { "no RPG Maker data found".into() } else { "no RPG Maker data found, and the program could not be opened (it may be encrypted)".into() })
}

fn subfolders(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
}

/// A zip appended to a program: where it starts and its data folder.
fn appended_zip(program: &Path) -> Result<Option<(u64, String)>, String> {
    let mut f = fs::File::open(program).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let tail_len = len.min(65_557 + 22);
    f.seek(SeekFrom::Start(len - tail_len)).map_err(|e| e.to_string())?;
    let mut tail = vec![0; tail_len as usize];
    f.read_exact(&mut tail).map_err(|e| e.to_string())?;
    let Some(at) = tail.windows(4).rposition(|w| w == b"PK\x05\x06") else { return Ok(None) };
    let e = &tail[at..];
    if e.len() < 22 {
        return Ok(None);
    }
    let cd_size = u32::from_le_bytes(e[12..16].try_into().unwrap_or_default()) as u64;
    let cd_offset = u32::from_le_bytes(e[16..20].try_into().unwrap_or_default()) as u64;
    let eocd = len - tail_len + at as u64;
    let Some(start) = eocd.checked_sub(cd_size).and_then(|x| x.checked_sub(cd_offset)) else { return Ok(None) };
    if start == 0 {
        // a plain zip, not a program with one appended
        return Ok(None);
    }
    let mut z = zip::ZipArchive::new(Part::new(fs::File::open(program).map_err(|e| e.to_string())?, start, eocd + 22 + u16::from_le_bytes([e[20], e[21]]) as u64 - start)?).map_err(|e| e.to_string())?;
    for d in DATA_DIRS {
        if z.by_name(&format!("{d}/System.json")).is_ok() {
            return Ok(Some((start, d.to_string())));
        }
    }
    Ok(None)
}

/// A part of a file, seen as a file of its own.
struct Part {
    f: fs::File,
    start: u64,
    len: u64,
    at: u64,
}

impl Part {
    fn new(f: fs::File, start: u64, len: u64) -> Result<Self, String> {
        Ok(Self { f, start, len, at: 0 })
    }
}

impl Read for Part {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.len.saturating_sub(self.at) as usize;
        let n = buf.len().min(left);
        if n == 0 {
            return Ok(0);
        }
        self.f.seek(SeekFrom::Start(self.start + self.at))?;
        let got = self.f.read(&mut buf[..n])?;
        self.at += got as u64;
        Ok(got)
    }
}

impl Seek for Part {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let to = match pos {
            SeekFrom::Start(n) => n as i64,
            SeekFrom::End(n) => self.len as i64 + n,
            SeekFrom::Current(n) => self.at as i64 + n,
        };
        if to < 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "before the start"));
        }
        self.at = to as u64;
        Ok(self.at)
    }
}

/// The game's data files (those [`crate::rpgm::wanted`]), by file name.
pub fn data_files(folder: &Path, layout: &Layout) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut out = BTreeMap::new();
    match layout {
        Layout::Loose { data } => {
            for e in fs::read_dir(folder.join(data)).map_err(|e| e.to_string())?.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if crate::rpgm::wanted(&name) {
                    out.insert(name, fs::read(e.path()).map_err(|e| e.to_string())?);
                }
            }
        }
        Layout::NwZip { program, zip_at, data } => {
            let mut z = open_zip(&folder.join(program), *zip_at)?;
            let names: Vec<String> = z.file_names().filter_map(|n| n.ok().map(|n| n.into_owned())).collect();
            for n in names {
                if let Some(name) = n.strip_prefix(&format!("{data}/"))
                    && !name.contains('/')
                    && crate::rpgm::wanted(name)
                {
                    let mut f = z.by_name(&n).map_err(|e| e.to_string())?;
                    let mut bytes = Vec::new();
                    f.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                    out.insert(name.to_string(), bytes);
                }
            }
        }
        Layout::Enigma { program, data } => {
            let bytes = fs::read(folder.join(program)).map_err(|e| e.to_string())?;
            let prefix = format!("%default folder%/{}/", data.to_ascii_lowercase());
            for (key, e) in evb::files(&bytes)? {
                if let Some(name) = key.strip_prefix(&prefix)
                    && !name.contains('/')
                {
                    let real = e.path.rsplit('/').next().unwrap_or(name).to_string();
                    if crate::rpgm::wanted(&real) {
                        out.insert(real, evb::read(&bytes, &e)?);
                    }
                }
            }
        }
    }
    Ok(out)
}

fn open_zip(program: &Path, zip_at: u64) -> Result<zip::ZipArchive<Part>, String> {
    let f = fs::File::open(program).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    zip::ZipArchive::new(Part::new(f, zip_at, len - zip_at)?).map_err(|e| e.to_string())
}

/// Where the copy's data files go.
pub fn copy_data_dir(copy: &Path, layout: &Layout) -> PathBuf {
    match layout {
        Layout::Loose { data } => copy.join(data),
        Layout::NwZip { program, data, .. } | Layout::Enigma { program, data } => Path::new(program).parent().map(|p| copy.join(p)).unwrap_or_else(|| copy.to_path_buf()).join(data),
    }
}

/// Make the playable copy of `folder` at `copy` (a new folder), unpacking
/// what is packed. `progress` is told files done of all.
pub fn make_copy(folder: &Path, layout: &Layout, copy: &Path, progress: &mut dyn FnMut(u64, u64), cancelled: &dyn Fn() -> bool) -> Result<(), String> {
    if copy.exists() {
        return Err(format!("{} is there already", copy.display()));
    }
    let files = all_files(folder);
    let total = files.len() as u64;
    let skip = match layout {
        Layout::NwZip { program, .. } => Some(folder.join(program)),
        _ => None,
    };
    let work = copy.with_extension("making");
    if work.exists() {
        // a copy left half made: begun again
        fs::remove_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    }
    for (n, f) in files.iter().enumerate() {
        if cancelled() {
            let _ = fs::remove_dir_all(&work);
            return Err("cancelled".into());
        }
        let rel = f.strip_prefix(folder).map_err(|e| e.to_string())?;
        let to = work.join(rel);
        if let Some(dir) = to.parent() {
            fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        if Some(f) == skip.as_ref() {
            // nw.js alone: the bytes before the zip
            if let Layout::NwZip { zip_at, .. } = layout {
                let mut src = fs::File::open(f).map_err(|e| e.to_string())?;
                let mut out = fs::File::create(&to).map_err(|e| e.to_string())?;
                std::io::copy(&mut (&mut src).take(*zip_at), &mut out).map_err(|e| e.to_string())?;
            }
        } else {
            fs::copy(f, &to).map_err(|e| format!("{}: {e}", rel.display()))?;
        }
        progress(n as u64 + 1, total);
    }
    // the packed files, out beside the program
    match layout {
        Layout::NwZip { program, zip_at, .. } => {
            let base = Path::new(program).parent().map(|p| work.join(p)).unwrap_or_else(|| work.clone());
            let mut z = open_zip(&folder.join(program), *zip_at)?;
            for i in 0..z.len() {
                let mut e = z.by_index(i).map_err(|e| e.to_string())?;
                let Some(rel) = e.enclosed_name() else { continue };
                let to = base.join(rel);
                if e.is_dir() {
                    fs::create_dir_all(&to).map_err(|e| e.to_string())?;
                    continue;
                }
                if let Some(dir) = to.parent() {
                    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                let mut out = fs::File::create(&to).map_err(|e| e.to_string())?;
                std::io::copy(&mut e, &mut out).map_err(|e| e.to_string())?;
            }
        }
        Layout::Enigma { program, .. } => {
            let base = Path::new(program).parent().map(|p| work.join(p)).unwrap_or_else(|| work.clone());
            let bytes = fs::read(folder.join(program)).map_err(|e| e.to_string())?;
            for (key, e) in evb::files(&bytes)? {
                let Some(rel) = key.strip_prefix("%default folder%/") else { continue };
                let rel = e.path.split_once('/').map_or(rel, |(_, r)| r);
                let Some(safe) = safe_rel(rel) else { continue };
                let to = base.join(safe);
                if let Some(dir) = to.parent() {
                    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                fs::write(&to, evb::read(&bytes, &e)?).map_err(|e| e.to_string())?;
            }
        }
        Layout::Loose { .. } => {}
    }
    fs::rename(&work, copy).map_err(|e| format!("{}: {e}", copy.display()))
}

/// A path inside the box that stays inside the folder.
fn safe_rel(rel: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in rel.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            return None;
        }
        out.push(part);
    }
    Some(out)
}

fn all_files(folder: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![folder.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            // links are not followed out of the game
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(p),
                Ok(t) if t.is_file() => out.push(p),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// A new empty folder for a test.
#[cfg(test)]
pub fn tests_scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hyrust-localize-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn scratch(name: &str) -> PathBuf {
        tests_scratch(name)
    }

    #[allow(dead_code)]
    fn unused(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("hyrust-localize-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn loose_and_appended_games_are_found_read_and_copied() {
        let root = scratch("source");
        // loose MZ
        let mz = root.join("mz");
        fs::create_dir_all(mz.join("data")).unwrap();
        fs::write(mz.join("data").join("System.json"), b"{}").unwrap();
        fs::write(mz.join("data").join("Map001.json"), b"{}").unwrap();
        fs::write(mz.join("data").join("MapInfos.json"), b"[]").unwrap();
        let Found::Rpgm(layout) = look(&mz) else { panic!() };
        assert_eq!(layout, Layout::Loose { data: "data".into() });
        assert_eq!(data_files(&mz, &layout).unwrap().keys().cloned().collect::<Vec<_>>(), ["Map001.json", "System.json"]);
        // nw.js with the game appended
        let nw = root.join("nw");
        fs::create_dir_all(&nw).unwrap();
        let mut program = vec![b'M', b'Z'];
        program.resize(1_200_000, 7);
        let mut zipped = std::io::Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut zipped);
            for (n, b) in [("package.json", &b"{\"main\":\"index.html\"}"[..]), ("www/data/System.json", b"{\"gameTitle\":\"x\"}"), ("www/index.html", b"<html>")] {
                z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(b).unwrap();
            }
            z.finish().unwrap();
        }
        let at = program.len() as u64;
        program.extend_from_slice(zipped.get_ref());
        fs::write(nw.join("Game.exe"), &program).unwrap();
        fs::write(nw.join("nw.dll"), b"dll").unwrap();
        let Found::Rpgm(layout) = look(&nw) else { panic!("{:?}", look(&nw)) };
        assert_eq!(layout, Layout::NwZip { program: "Game.exe".into(), zip_at: at, data: "www/data".into() });
        assert_eq!(data_files(&nw, &layout).unwrap()["System.json"], b"{\"gameTitle\":\"x\"}");
        let copy = root.join("nw (English)");
        make_copy(&nw, &layout, &copy, &mut |_, _| {}, &|| false).unwrap();
        assert_eq!(fs::metadata(copy.join("Game.exe")).unwrap().len(), at);
        assert!(copy.join("www").join("data").join("System.json").is_file() && copy.join("package.json").is_file() && copy.join("nw.dll").is_file());
        assert_eq!(copy_data_dir(&copy, &layout), copy.join("www/data"));
        // the original is untouched
        assert_eq!(fs::metadata(nw.join("Game.exe")).unwrap().len(), program.len() as u64);
        assert!(make_copy(&nw, &layout, &copy, &mut |_, _| {}, &|| false).is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_enigma_box_is_found_and_unpacked_beside_its_program() {
        let root = scratch("enigma");
        let g = root.join("g");
        fs::create_dir_all(&g).unwrap();
        let mut program = crate::evb::tests_made_up(&[("System.json", b"{}"), ("Map001.json", b"{\"events\":[]}")], "www/data");
        program.resize(program.len().max(1_100_000), 0);
        fs::write(g.join("Game.exe"), &program).unwrap();
        let Found::Rpgm(layout) = look(&g) else { panic!("{:?}", look(&g)) };
        assert!(!layout.playable());
        assert_eq!(data_files(&g, &layout).unwrap()["Map001.json"], b"{\"events\":[]}");
        let copy = root.join("g (English)");
        make_copy(&g, &layout, &copy, &mut |_, _| {}, &|| false).unwrap();
        assert!(copy.join("www").join("data").join("System.json").is_file());
        fs::remove_dir_all(&root).unwrap();
    }
}
