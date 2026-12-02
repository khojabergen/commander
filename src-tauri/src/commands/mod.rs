pub mod databases;
pub mod dumps;
pub mod forwards;
pub mod groups;
pub mod hosts;
pub mod import;
pub mod keys;
pub mod local;
pub mod local_sessions;
pub mod mcp;
pub mod sessions;
pub mod settings;
pub mod sftp;
pub mod snippets;
pub mod vault;

/// Command error, sent to the frontend as its message string.
pub struct Error(String);

impl<E: std::fmt::Display> From<E> for Error {
    fn from(e: E) -> Self {
        Self(e.to_string())
    }
}

impl serde::Serialize for Error {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

/// Result type of every command.
pub type Result<T> = std::result::Result<T, Error>;
