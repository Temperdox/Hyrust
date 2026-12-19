//! Offline translation of RPG Maker MV and MZ games for Nexus.
//!
//! - [`source`]: where a game's data is (loose, nw.js-appended, Enigma
//!   Virtual Box) and making the playable copy;
//! - [`evb`]: reading an Enigma Virtual Box, with its aPLib unpacking;
//! - [`rpgm`]: the text a player sees, with its places, and writing it back;
//! - [`codes`]: the control codes in that text, kept out of the model's hands;
//! - [`job`]: the context pass, the translation pass, the checks, the report;
//! - [`ollama`]: the local model.

pub mod codes;
pub mod evb;
pub mod job;
pub mod ollama;
pub mod rpgm;
pub mod source;
