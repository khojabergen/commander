//! The local filesystem in the same shape as the remote one. Blocking calls run on tokio's
//! blocking pool so callers never stall an async runtime thread.

use super::{Entry, Fs};
use crate::{Error, Result};
use std::fs::Metadata;
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;

/// The local filesystem.
pub struct Local;

impl Fs for Local {
    type File = tokio::fs::File;

    async fn stat(&self, path: &str) -> Result<Entry> {
        blocking(path, |path| {
            Ok(entry(path, std::fs::symlink_metadata(path)?))
        })
        .await
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        blocking(path, |path| {
            let mut entries = Vec::new();
            for item in std::fs::read_dir(path)? {
                // Entries the OS will not describe (locked system files) are left out, not fatal.
                if let Ok((item, meta)) = item.and_then(|item| Ok((item.path(), item.metadata()?)))
                {
                    entries.push(entry(&item, meta));
                }
            }
            Ok(entries)
        })
        .await
    }

    async fn mkdir(&self, path: &str) -> Result<()> {
        Ok(tokio::fs::create_dir(path).await?)
    }

    async fn remove(&self, path: &str) -> Result<()> {
        blocking(path, |path| {
            let meta = std::fs::symlink_metadata(path)?;
            if meta.is_dir() {
                return Ok(std::fs::remove_dir_all(path)?);
            }
            // A directory symlink on Windows is removed as a directory.
            std::fs::remove_file(path)
                .or_else(|e| match meta.is_symlink() {
                    true => std::fs::remove_dir(path),
                    false => Err(e),
                })
                .map_err(Error::from)
        })
        .await
    }

    async fn open(&self, path: &str) -> Result<Self::File> {
        Ok(tokio::fs::File::open(path).await?)
    }

    async fn create(&self, path: &str) -> Result<Self::File> {
        Ok(tokio::fs::File::create(path).await?)
    }

    async fn replace(&self, from: &str, to: &str) -> Result<()> {
        Ok(tokio::fs::rename(from, to).await?)
    }

    fn join(&self, dir: &str, name: &str) -> Result<String> {
        check_name(name)?;
        Ok(Path::new(dir).join(name).to_string_lossy().into_owned())
    }
}

/// Fails unless `name`, typically sent by a server, is one plain file name this OS can create as
/// it is: no separators, `.`, `..` or drive, and on Windows none of the characters, trailing dots
/// or spaces, or device names (`CON`, `NUL`, `COM1` ...) it rejects or treats specially.
pub fn check_name(name: &str) -> Result<()> {
    let mut parts = Path::new(name).components();
    let single = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(part)), None) if part == name
    );
    if single && !(cfg!(windows) && windows_rejects(name)) {
        return Ok(());
    }
    Err(Error::Name(name.into()))
}

fn windows_rejects(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered = stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(stem.as_bytes()[3], b'1'..=b'9');
    name.ends_with(['.', ' '])
        || name.contains(|c: char| c < ' ' || r#"<>:"/\|?*"#.contains(c))
        || ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || numbered
}

/// Renames or moves a file or directory; refuses to replace something that already exists.
pub async fn rename(from: &str, to: &str) -> Result<()> {
    let to = to.to_string();
    blocking(from, move |from| {
        let case_only = from.to_string_lossy().eq_ignore_ascii_case(&to);
        if !(case_only && same_file(from, Path::new(&to))) && std::fs::symlink_metadata(&to).is_ok()
        {
            return Err(Error::Invalid("an item with that name already exists"));
        }
        Ok(std::fs::rename(from, &to)?)
    })
    .await
}

/// The user's home directory.
pub fn home() -> Result<String> {
    let dirs = directories::BaseDirs::new().ok_or(Error::Invalid("no home directory"))?;
    Ok(dirs.home_dir().to_string_lossy().into_owned())
}

/// Filesystem roots: the drives that exist on Windows (`C:\`, `D:\` ...), `/` elsewhere.
pub async fn roots() -> Result<Vec<String>> {
    if !cfg!(windows) {
        return Ok(vec!["/".into()]);
    }
    blocking("", |_| {
        let drives = (b'A'..=b'Z').map(|letter| format!("{}:\\", letter as char));
        Ok(drives.filter(|root| Path::new(root).exists()).collect())
    })
    .await
}

async fn blocking<T: Send + 'static>(
    path: &str,
    work: impl FnOnce(&Path) -> Result<T> + Send + 'static,
) -> Result<T> {
    let path = path.to_string();
    tokio::task::spawn_blocking(move || work(Path::new(&path)))
        .await
        .map_err(std::io::Error::other)?
}

fn entry(path: &Path, link: Metadata) -> Entry {
    let name = path.file_name().unwrap_or(path.as_os_str());
    let name = name.to_string_lossy().into_owned();
    let meta = match link.is_symlink() {
        true => std::fs::metadata(path).unwrap_or_else(|_| link.clone()),
        false => link.clone(),
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    Entry {
        hidden: name.starts_with('.') || hidden_attribute(&link),
        is_dir: meta.is_dir(),
        is_symlink: link.is_symlink(),
        size: if meta.is_dir() { 0 } else { meta.len() },
        modified: modified.map(|age| age.as_secs() as i64),
        permissions: mode(&meta),
        path: path.to_string_lossy().into_owned(),
        name,
    }
}

#[cfg(windows)]
fn hidden_attribute(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0
}

#[cfg(not(windows))]
fn hidden_attribute(_: &Metadata) -> bool {
    false
}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

/// Windows volumes are case-insensitive, so a case-only change names the same file.
#[cfg(not(unix))]
fn same_file(_: &Path, _: &Path) -> bool {
    true
}

#[cfg(unix)]
fn mode(meta: &Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(meta.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode(_: &Metadata) -> Option<u32> {
    None
}
