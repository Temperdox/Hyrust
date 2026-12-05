//! Compute every hash Hyrust tracks in a single pass over the bytes.

use std::io::{self, Read};
use std::path::Path;

use hyrust_core::{Blake3, Md5, Sha1, Sha256};
use sha2::Digest;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileHashes {
    pub sha256: Sha256,
    pub md5: Md5,
    pub sha1: Sha1,
    pub blake3: Blake3,
    pub size: u64,
}

pub struct MultiHasher {
    sha256: sha2::Sha256,
    md5: md5::Md5,
    sha1: sha1::Sha1,
    blake3: blake3::Hasher,
    size: u64,
}

impl Default for MultiHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiHasher {
    pub fn new() -> Self {
        Self {
            sha256: sha2::Sha256::new(),
            md5: md5::Md5::new(),
            sha1: sha1::Sha1::new(),
            blake3: blake3::Hasher::new(),
            size: 0,
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.sha256.update(bytes);
        self.md5.update(bytes);
        self.sha1.update(bytes);
        self.blake3.update(bytes);
        self.size += bytes.len() as u64;
    }

    pub fn finish(self) -> FileHashes {
        FileHashes {
            sha256: Sha256(to_array(&self.sha256.finalize())),
            md5: Md5(to_array(&self.md5.finalize())),
            sha1: Sha1(to_array(&self.sha1.finalize())),
            blake3: Blake3(*self.blake3.finalize().as_bytes()),
            size: self.size,
        }
    }
}

fn to_array<const N: usize>(digest: &[u8]) -> [u8; N] {
    digest.try_into().expect("digest length matches hash type")
}

pub fn hash_bytes(bytes: &[u8]) -> FileHashes {
    let mut h = MultiHasher::new();
    h.update(bytes);
    h.finish()
}

pub fn hash_reader<R: Read>(mut reader: R) -> io::Result<FileHashes> {
    let mut h = MultiHasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finish())
}

pub fn hash_file(path: impl AsRef<Path>) -> io::Result<FileHashes> {
    hash_reader(std::fs::File::open(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_vectors() {
        let h = hash_bytes(b"abc");
        assert_eq!(
            h.sha256.to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(h.md5.to_hex(), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(h.sha1.to_hex(), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            h.blake3.to_hex(),
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
        );
        assert_eq!(h.size, 3);
    }

    #[test]
    fn reader_matches_bytes() {
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        assert_eq!(hash_bytes(&data), hash_reader(&data[..]).unwrap());
    }
}
