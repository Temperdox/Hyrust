//! Enigma Virtual Box: the files packed into a game's program.
//!
//! The layout, as `evbunpack` (mos9527, MIT) reads it for packer 9.70 and
//! later: the bytes `EVB\0` start a 64-byte pack header, then the main
//! node, then every node of the tree in order (a folder's children follow
//! it). A node is a 16-byte header (`size`, 8 unknown, `objects_count`),
//! its name in UTF-16 ending in a zero, and a type byte (2 a file, 3 a
//! folder). A file has 53 bytes more (its sizes); a folder 25 bytes we
//! skip. The files' contents come after the table, one after another in
//! the table's order. A file whose stored size differs from its size is
//! in aPLib-compressed chunks, after a table of chunk sizes.
//!
//! Only read here. The packer's older (7.80) interleaved layout is not.

use std::collections::BTreeMap;

const MAGIC: &[u8] = b"EVB\0";
const PACK_HEADER: usize = 64;
const NODE_HEADER: usize = 16;
const FILE_EXTRA: usize = 53;
const FOLDER_EXTRA: usize = 25;
const TYPE_FILE: u8 = 2;
const TYPE_FOLDER: u8 = 3;
/// Files bigger than this are not read out (a game's text is small).
const MOST: u64 = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its path in the box, `/` between parts, the box's root folder
    /// (`%DEFAULT FOLDER%`, the program's own folder) first.
    pub path: String,
    pub offset: u64,
    pub size: u64,
    pub stored: u64,
}

/// The files of the box in `data` (the whole program), by path.
pub fn files(data: &[u8]) -> Result<BTreeMap<String, Entry>, String> {
    let start = find(data, MAGIC).ok_or("no Enigma Virtual Box in this program")?;
    let mut r = Reader { data, at: start };
    let header = r.take(PACK_HEADER)?;
    if &header[..4] != MAGIC {
        return Err("not an Enigma Virtual Box".into());
    }
    // the main node
    let main_size = r.u32()? as u64;
    r.take(8)?;
    let main_count = r.u32()? as u64;
    let mut content = r.at as u64 + main_size - 12;
    r.at -= 1;
    // a stack of folders: their path and how many children are still to come
    let mut stack: Vec<(String, u64)> = vec![(String::new(), main_count)];
    let mut out = BTreeMap::new();
    let mut seen = 0u64;
    let mut most = main_count;
    while seen < most {
        r.take(NODE_HEADER - 4)?;
        let count = r.u32()? as u64;
        let name = r.utf16()?;
        let kind = r.u8()?;
        // the folder it is in: the innermost that still has children to come
        while stack.last().is_some_and(|(_, left)| *left == 0) && stack.len() > 1 {
            stack.pop();
        }
        let parent = stack.last_mut().ok_or("a broken box")?;
        parent.1 = parent.1.saturating_sub(1);
        let path = if parent.0.is_empty() { name.clone() } else { format!("{}/{}", parent.0, name) };
        seen += 1;
        match kind {
            TYPE_FILE => {
                let extra = r.take(FILE_EXTRA)?;
                let size = u32::from_le_bytes(extra[2..6].try_into().unwrap_or_default()) as u64;
                let stored = u32::from_le_bytes(extra[49..53].try_into().unwrap_or_default()) as u64;
                out.insert(path.to_ascii_lowercase(), Entry { path, offset: content, size, stored });
                content += stored;
            }
            TYPE_FOLDER => {
                r.take(FOLDER_EXTRA)?;
                most += count;
                stack.push((path, count));
            }
            _ => break,
        }
        if seen > 1_000_000 {
            return Err("a box with too many files".into());
        }
    }
    Ok(out)
}

/// A file's bytes, unpacked when packed.
pub fn read(data: &[u8], e: &Entry) -> Result<Vec<u8>, String> {
    if e.size > MOST {
        return Err(format!("{} is too big to read", e.path));
    }
    let at = e.offset as usize;
    let stored = data.get(at..at + e.stored as usize).ok_or_else(|| format!("{} runs past the end of the program", e.path))?;
    if e.size == e.stored {
        return Ok(stored.to_vec());
    }
    // a table of chunks: its size (with its own 8 bytes), then 12 bytes a
    // chunk (the chunk's packed size first), then the chunks
    let table = u32::from_le_bytes(stored.get(..4).ok_or("a broken packed file")?.try_into().unwrap_or_default()) as usize;
    let sizes = stored.get(8..table).ok_or("a broken packed file")?;
    let mut out = Vec::with_capacity(e.size as usize);
    let mut at = table;
    for c in sizes.chunks(12) {
        if c.len() < 4 {
            break;
        }
        let n = u32::from_le_bytes(c[..4].try_into().unwrap_or_default()) as usize;
        if n == 0 {
            continue;
        }
        let chunk = stored.get(at..at + n).ok_or("a packed chunk runs past its file")?;
        aplib(chunk, &mut out)?;
        at += n;
    }
    if out.len() as u64 != e.size {
        return Err(format!("{}: unpacked {} bytes of {}", e.path, out.len(), e.size));
    }
    Ok(out)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let s = self.data.get(self.at..self.at + n).ok_or("the box ends early")?;
        self.at += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap_or_default()))
    }
    fn utf16(&mut self) -> Result<String, String> {
        let mut units = Vec::new();
        loop {
            let b = self.take(2)?;
            let u = u16::from_le_bytes([b[0], b[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
            if units.len() > 4096 {
                return Err("a name with no end".into());
            }
        }
        Ok(String::from_utf16_lossy(&units))
    }
}

// ---------------------------------------------------------------- aPLib

/// aPLib's raw stream (no header), as Enigma packs a chunk, appended to `out`.
pub fn aplib(src: &[u8], out: &mut Vec<u8>) -> Result<(), String> {
    let start = out.len();
    let mut s = Bits { src, at: 0, tag: 0, left: 0 };
    let bad = || "a broken packed chunk".to_string();
    out.push(*src.first().ok_or_else(bad)?);
    s.at = 1;
    let mut last: usize = 0;
    let mut after_match = false;
    let copy = |out: &mut Vec<u8>, offs: usize, len: usize| -> Result<(), String> {
        if offs == 0 || offs > out.len() - start {
            return Err("a packed chunk points before its start".into());
        }
        for _ in 0..len {
            let b = out[out.len() - offs];
            out.push(b);
        }
        Ok(())
    };
    loop {
        if out.len() - start > 64 * 1024 * 1024 {
            return Err("a packed chunk unpacks too big".into());
        }
        if s.bit()? == 0 {
            out.push(s.byte()?);
            after_match = false;
        } else if s.bit()? == 0 {
            let mut offs = s.gamma()?;
            if !after_match && offs == 2 {
                let len = s.gamma()?;
                copy(out, last, len)?;
            } else {
                offs -= if after_match { 2 } else { 3 };
                offs = (offs << 8) + s.byte()? as usize;
                let mut len = s.gamma()?;
                if offs >= 32000 {
                    len += 1;
                }
                if offs >= 1280 {
                    len += 1;
                }
                if offs < 128 {
                    len += 2;
                }
                copy(out, offs, len)?;
                last = offs;
            }
            after_match = true;
        } else if s.bit()? == 0 {
            let b = s.byte()? as usize;
            let len = 2 + (b & 1);
            let offs = b >> 1;
            if offs == 0 {
                break;
            }
            copy(out, offs, len)?;
            last = offs;
            after_match = true;
        } else {
            let mut offs = 0;
            for _ in 0..4 {
                offs = (offs << 1) | s.bit()?;
            }
            if offs == 0 {
                out.push(0);
            } else {
                copy(out, offs, 1)?;
            }
            after_match = false;
        }
    }
    Ok(())
}

struct Bits<'a> {
    src: &'a [u8],
    at: usize,
    tag: u8,
    left: u8,
}

impl Bits<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let b = *self.src.get(self.at).ok_or("a packed chunk ends early")?;
        self.at += 1;
        Ok(b)
    }
    fn bit(&mut self) -> Result<usize, String> {
        if self.left == 0 {
            self.tag = self.byte()?;
            self.left = 8;
        }
        let b = (self.tag >> 7) & 1;
        self.tag <<= 1;
        self.left -= 1;
        Ok(b as usize)
    }
    fn gamma(&mut self) -> Result<usize, String> {
        let mut v = 1usize;
        loop {
            v = (v << 1) + self.bit()?;
            if v > 1 << 30 {
                return Err("a packed chunk with a run too long".into());
            }
            if self.bit()? == 0 {
                break;
            }
        }
        Ok(v)
    }
}

/// A box laid out as described above: `files` in the folder `dir` (e.g.
/// `www/data`) under the program's own folder. For tests.
#[cfg(test)]
pub fn tests_made_up(files: &[(&str, &[u8])], dir: &str) -> Vec<u8> {
    fn node(out: &mut Vec<u8>, count: u32, name: &str, kind: u8) {
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&count.to_le_bytes());
        for u in name.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0, kind]);
    }
    let mut table = Vec::new();
    let folders: Vec<&str> = std::iter::once("%DEFAULT FOLDER%").chain(dir.split('/').filter(|d| !d.is_empty())).collect();
    for (i, f) in folders.iter().enumerate() {
        let count = if i + 1 == folders.len() { files.len() as u32 } else { 1 };
        node(&mut table, count, f, TYPE_FOLDER);
        table.extend_from_slice(&[0; FOLDER_EXTRA]);
    }
    for (name, bytes) in files {
        node(&mut table, 0, name, TYPE_FILE);
        let mut extra = [0u8; FILE_EXTRA];
        extra[2..6].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        extra[49..53].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        table.extend_from_slice(&extra);
    }
    let mut out = b"MZ program bytes".to_vec();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&[0; PACK_HEADER - 4]);
    // the main node: content starts `size - 12` past its end, and the
    // table starts one byte before its end
    let size = (table.len() + 12 - 1) as u32;
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&[0; 8]);
    out.extend_from_slice(&1u32.to_le_bytes());
    out.pop();
    out.extend_from_slice(&table);
    for (_, bytes) in files {
        out.extend_from_slice(bytes);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aplib_literals_short_matches_and_the_end() {
        // 'a', then bits 0 0 (two literals) and 1 1 0 + byte 0 (the end)
        let mut out = Vec::new();
        aplib(&[0x61, 0x30, 0x62, 0x63, 0x00], &mut out).unwrap();
        assert_eq!(out, b"abc");
        // 'a', then 1 1 1 0 0 0 1 (one byte from one back), then the end
        let mut out = Vec::new();
        aplib(&[0x61, 0xE3, 0x80, 0x00], &mut out).unwrap();
        assert_eq!(out, b"aa");
        // 'a' 'b' 'c', then 1 0 with gamma 3 (high part 0), low byte 3 and
        // gamma 4 (a length of 6 at an offset under 128), then the end
        let mut out = Vec::new();
        aplib(&[0x61, 0x29, 0x62, 0x63, 0x03, 0x30, 0x00], &mut out).unwrap();
        assert_eq!(out, b"abcabcabc");
        // a match before the start is refused, not a panic
        let mut out = Vec::new();
        assert!(aplib(&[0x61, 0xF8, 0x00], &mut out).is_err());
        assert!(aplib(&[], &mut Vec::new()).is_err());
    }

    #[test]
    fn a_box_is_read_back() {
        let data = tests_made_up(&[("System.json", b"{\"a\":1}"), ("Map001.json", b"[]")], "");
        let files = files(&data).unwrap();
        let e = &files["%default folder%/system.json"];
        assert_eq!(e.path, "%DEFAULT FOLDER%/System.json");
        assert_eq!(read(&data, e).unwrap(), b"{\"a\":1}");
        assert_eq!(read(&data, &files["%default folder%/map001.json"]).unwrap(), b"[]");
        assert!(super::files(b"MZ nothing here").is_err());
    }
}
