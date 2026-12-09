//! A picture's colour signature (`hyrust_core::colour`) from its encoded
//! bytes: a thumbnail, as the store keeps it.

use hyrust_core::colour::{ColourSig, sample};

/// The signature of an encoded picture; None when it does not decode.
pub fn colour_signature(bytes: &[u8]) -> Option<ColourSig> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    Some(sample(rgba.as_raw(), rgba.width() as usize, rgba.height() as usize))
}
