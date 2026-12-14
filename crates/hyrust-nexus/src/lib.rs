//! Nexus's work on the server: reading game sites for new releases and
//! download links ([`read`]), and the queue that runs those checks and
//! downloads release archives to the NAS ([`worker`]). What is found is
//! kept through `hyrust-library` (`nexus_work`).

pub mod read;
pub mod worker;

pub use worker::Nexus;
