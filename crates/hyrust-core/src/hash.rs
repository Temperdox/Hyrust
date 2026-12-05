//! Fixed-size content hashes.
//!
//! SHA256 is the public identity of a file, matching Hydrus and every booru.
//! MD5 and SHA1 are kept for source lookups. BLAKE3 is the internal integrity
//! hash because it is far faster to compute and verify.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq, Clone)]
pub enum HashParseError {
    #[error("expected {expected} hex characters, got {got}")]
    WrongLength { expected: usize, got: usize },
    #[error("invalid hex character {0:?}")]
    InvalidHex(char),
}

fn hex_val(b: u8) -> Result<u8, HashParseError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        other => Err(HashParseError::InvalidHex(other as char)),
    }
}

/// Decode exactly `N` bytes of lowercase or uppercase hex.
pub fn decode_hex<const N: usize>(s: &str) -> Result<[u8; N], HashParseError> {
    let bytes = s.as_bytes();
    if bytes.len() != N * 2 {
        return Err(HashParseError::WrongLength {
            expected: N * 2,
            got: bytes.len(),
        });
    }
    let mut out = [0u8; N];
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_val(bytes[2 * i])?;
        let lo = hex_val(bytes[2 * i + 1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

/// Encode bytes as lowercase hex.
pub fn encode_hex(bytes: &[u8]) -> String {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(TABLE[(b >> 4) as usize] as char);
        s.push(TABLE[(b & 0x0f) as usize] as char);
    }
    s
}

macro_rules! hash_type {
    ($name:ident, $len:literal, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(pub [u8; $len]);

        impl $name {
            pub const LEN: usize = $len;

            pub fn from_hex(s: &str) -> Result<Self, HashParseError> {
                decode_hex::<$len>(s).map(Self)
            }

            pub fn to_hex(&self) -> String {
                encode_hex(&self.0)
            }

            pub fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }
        }

        impl From<[u8; $len]> for $name {
            fn from(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }
        }

        impl FromStr for $name {
            type Err = HashParseError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::from_hex(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }
    };
}

hash_type!(
    Sha256,
    32,
    "SHA-256 digest. The canonical identity of a file."
);
hash_type!(Md5, 16, "MD5 digest, kept for booru and source lookups.");
hash_type!(Sha1, 20, "SHA-1 digest, kept for booru and source lookups.");
hash_type!(
    Blake3,
    32,
    "BLAKE3 digest, used for fast internal integrity checks."
);

impl Sha256 {
    /// The two hex characters that select the fan-out directory in the file store.
    pub fn dir_prefix(&self) -> String {
        encode_hex(&self.0[..1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let h = Sha256([0xab; 32]);
        let hex = h.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(Sha256::from_hex(&hex).unwrap(), h);
        assert_eq!(h.dir_prefix(), "ab");
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(
            Md5::from_hex("abc"),
            Err(HashParseError::WrongLength {
                expected: 32,
                got: 3
            })
        );
        assert_eq!(
            Md5::from_hex(&"zz".repeat(16)),
            Err(HashParseError::InvalidHex('z'))
        );
    }
}

hash_type!(
    Phash,
    8,
    "64-bit DCT perceptual hash, bit-compatible with Hydrus's shape perceptual hash."
);

impl Phash {
    /// A hash whose only set bit is the DC term: a flat, featureless image.
    pub const BLANK: Phash = Phash([0x80, 0, 0, 0, 0, 0, 0, 0]);

    pub fn as_u64(&self) -> u64 {
        u64::from_be_bytes(self.0)
    }

    pub fn from_u64(v: u64) -> Self {
        Phash(v.to_be_bytes())
    }

    /// Number of differing bits.
    pub fn hamming(&self, other: &Phash) -> u32 {
        (self.as_u64() ^ other.as_u64()).count_ones()
    }

    /// Hydrus discards hashes within distance 4 of the blank hash.
    pub fn is_blank(&self) -> bool {
        self.hamming(&Self::BLANK) <= 4
    }
}
