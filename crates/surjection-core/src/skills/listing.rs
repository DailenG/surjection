//! What a folder of skill entries looks like, read cheaply: a cache key for
//! the app's Skills listings (#49), which show each entry's name, kind,
//! link target and `SKILL.md` description.
//!
//! Per entry, sorted by name: its name; for a link or junction, its target
//! (as [`super::entry`] reads it); for a folder, and for a link to a folder
//! outside `skip` (the store, whose content its head commit covers), the
//! size and modification time of its `SKILL.md`; for a file, and a link to
//! a file outside `skip`, the file's own. No content is read. An edit that
//! keeps a file's size and modification time is not seen, as in
//! [`super::hash_cache`].

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::fs::Fs;
use crate::skills::{SKILL_FILE, confine, plain_target};

/// A file's size and modification time, or why it has none.
pub type Stamp = Result<(u64, Option<SystemTime>), io::ErrorKind>;

/// One entry of a [`folder`] listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: OsString,
    /// Where a link or junction points.
    pub link: Option<PathBuf>,
    /// The file itself, or the `SKILL.md` of a folder; behind a link, only
    /// when it points out of `skip`.
    pub stamp: Option<Stamp>,
}

/// The entries of a folder, or why it cannot be listed (`NotFound` when it
/// does not exist).
pub type Listing = Result<Vec<Listed>, io::ErrorKind>;

/// The [`Stamp`] of `path`, followed through links.
pub fn file(fs: &dyn Fs, path: &Path) -> Stamp {
    confine(fs, path).map_err(|_| io::ErrorKind::InvalidInput)?;
    stamp(path)
}

/// The [`Listing`] of `dir`; `SKILL.md` files are not stamped behind links
/// into `skip`.
pub fn folder(fs: &dyn Fs, dir: &Path, skip: &Path) -> Listing {
    confine(fs, dir).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut out = Vec::new();
    for item in std::fs::read_dir(dir).map_err(|err| err.kind())? {
        let item = item.map_err(|err| err.kind())?;
        // The entry's own metadata (a link is not followed); on Windows it
        // comes with the listing, without another call.
        let meta = item.metadata().map_err(|err| err.kind())?;
        let path = item.path();
        let (link, stamp) = if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path).map_err(|err| err.kind())?;
            let target = plain_target(&path, target);
            let stamp = (!target.starts_with(skip)).then(|| followed(&path));
            (Some(target), stamp)
        } else if meta.is_dir() {
            (None, Some(self::stamp(&path.join(SKILL_FILE))))
        } else {
            (None, Some(Ok((meta.len(), meta.modified().ok()))))
        };
        out.push(Listed {
            name: item.file_name(),
            link,
            stamp,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The [`Stamp`] of what the link at `path` points to: a file's own, a
/// folder's `SKILL.md`.
fn followed(path: &Path) -> Stamp {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => stamp(&path.join(SKILL_FILE)),
        Ok(meta) => Ok((meta.len(), meta.modified().ok())),
        Err(err) => Err(err.kind()),
    }
}

fn stamp(path: &Path) -> Stamp {
    std::fs::metadata(path)
        .map(|meta| (meta.len(), meta.modified().ok()))
        .map_err(|err| err.kind())
}
