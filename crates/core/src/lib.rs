//! Core library for Commander: hosts storage, vault, SSH sessions and SFTP.
//! Keeps no dependency on Tauri so it can be tested on its own.

pub mod db;
mod error;
pub mod import;
pub mod live;
pub mod model;
pub mod mysql;
pub mod postgres;
pub mod pty;
pub mod sftp;
pub mod ssh;
pub mod vault;

pub use error::{Error, Result};
pub use vault::Vault;
pub use zeroize::Zeroizing;
