//! The Skills page listings, kept between window focuses (#49).
//!
//! `list_skills` and `list_skill_tool_dirs` run again on every window focus
//! and drift event. Each scope's last answer is kept with what it was
//! computed from, and served again while all of it reads the same:
//! - the store's head commit (every store change is a commit, made by the
//!   app, the CLI or a pull) and the state files the listings read (the
//!   ledger with the skill links, the trust file, the machine file);
//! - [`listing`] of every folder the answer shows: the client skill
//!   folders of the scope, the agents CLI folder (and its lock file), the
//!   project's manifest folders. Each entry's name, link target and
//!   `SKILL.md` size and time, so a skill added, removed, relinked or
//!   edited outside Surjection shows on the next request;
//! - for `list_skills`, the detected clients and where the agents CLI is.
//!
//! All of it is read before the answer is computed, so a change made while
//! it is computed shows on the next request. The drift watcher's event and
//! Refresh ([`super::apply::recheck`]) drop every answer: the write probes
//! behind the read-only flags are kept until then, as with the plan cache,
//! and Refresh also shows an edit of the store's files nobody committed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use surjection_core::apply::ledger::{LEDGER_FILE, LEDGER_KEY_FILE};
use surjection_core::brand;
use surjection_core::layering::trust::TRUST_FILE;
use surjection_core::skills::listing::{self, Listing, Stamp};
use surjection_core::store::{CommitId, MACHINE_FILE, Store};

use super::skills::{SkillList, SkillScope, ToolSkillDir};
use super::{CmdResult, Core};

/// What every listing depends on besides its folders.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Key {
    head: Option<CommitId>,
    state: Vec<Stamp>,
    /// `list_skills`: the detected clients, and where the agents CLI is.
    clients: Option<(Vec<&'static str>, Option<PathBuf>)>,
}

impl Key {
    /// The key of `core` now; `clients` for `list_skills`.
    pub(super) fn of(core: &Core, clients: Option<(Vec<&'static str>, Option<PathBuf>)>) -> Self {
        let state = core.home.state_dir();
        let fs = core.fs.as_ref();
        Self {
            head: Store::head_of(&core.home),
            state: [LEDGER_FILE, LEDGER_KEY_FILE, TRUST_FILE, MACHINE_FILE]
                .iter()
                .map(|name| listing::file(fs, &state.join(name)))
                .collect(),
            clients,
        }
    }
}

/// A folder or file an answer shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Watch {
    Folder(PathBuf),
    File(PathBuf),
}

/// What a [`Watch`] read.
#[derive(Debug, PartialEq, Eq)]
enum Seen {
    Folder(Listing),
    File(Stamp),
}

impl Watch {
    fn seen(&self, core: &Core, store: &Path) -> Seen {
        let fs = core.fs.as_ref();
        match self {
            Self::Folder(dir) => Seen::Folder(listing::folder(fs, dir, store)),
            Self::File(file) => Seen::File(listing::file(fs, file)),
        }
    }

    /// The manifest folders of the project at `root` (the legacy one too:
    /// creating either changes which one is read).
    pub(super) fn manifests(root: &Path) -> [Self; 2] {
        [
            Self::Folder(root.join(brand::PROJECT_DIR)),
            Self::Folder(root.join(brand::legacy::PROJECT_DIR)),
        ]
    }
}

/// What every [`Watch`] of `watches` reads now, in order. Each runs on its
/// own thread: a client folder with a few hundred links takes tens of
/// milliseconds to read, and a focus reads several.
fn read_all(core: &Core, watches: &[Watch]) -> Vec<Seen> {
    let store = core.home.store_dir();
    let store = store.as_path();
    std::thread::scope(|scope| {
        let reads: Vec<_> = watches
            .iter()
            .map(|watch| scope.spawn(move || watch.seen(core, store)))
            .collect();
        reads
            .into_iter()
            .map(|read| {
                read.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

struct Entry<T> {
    key: Key,
    watches: Vec<Watch>,
    seen: Vec<Seen>,
    value: T,
}

type Slot<T> = Mutex<HashMap<SkillScope, Entry<T>>>;

/// See the module documentation. One per process (the app's `Core`).
#[derive(Default)]
pub struct SkillsCache {
    /// Bumped by [`SkillsCache::invalidate`]: an answer computed across it
    /// is not kept.
    generation: AtomicU64,
    lists: Slot<SkillList>,
    tool_dirs: Slot<Vec<ToolSkillDir>>,
}

impl std::fmt::Debug for SkillsCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkillsCache").finish_non_exhaustive()
    }
}

impl SkillsCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Drops every answer; the next request of each computes it again.
    pub fn invalidate(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        lock(&self.lists).clear();
        lock(&self.tool_dirs).clear();
    }

    /// `list_skills` of `scope`: the kept answer, or `compute`'s.
    pub(super) fn list(
        &self,
        core: &Core,
        scope: &SkillScope,
        key: Key,
        watches: impl FnOnce() -> Option<Vec<Watch>>,
        compute: impl FnOnce() -> CmdResult<SkillList>,
    ) -> CmdResult<SkillList> {
        self.cached(&self.lists, core, scope, key, watches, compute)
    }

    /// `list_skill_tool_dirs` of `scope`: the kept answer, or `compute`'s.
    pub(super) fn tool_dirs(
        &self,
        core: &Core,
        scope: &SkillScope,
        key: Key,
        watches: impl FnOnce() -> Option<Vec<Watch>>,
        compute: impl FnOnce() -> CmdResult<Vec<ToolSkillDir>>,
    ) -> CmdResult<Vec<ToolSkillDir>> {
        self.cached(&self.tool_dirs, core, scope, key, watches, compute)
    }

    /// The answer kept for `scope` when its key is `key` and every watch
    /// reads the same; else `compute`'s, kept (an error is not) unless
    /// `watches` gives none or the cache was invalidated meanwhile.
    fn cached<T: Clone>(
        &self,
        slot: &Slot<T>,
        core: &Core,
        scope: &SkillScope,
        key: Key,
        watches: impl FnOnce() -> Option<Vec<Watch>>,
        compute: impl FnOnce() -> CmdResult<T>,
    ) -> CmdResult<T> {
        {
            let entries = lock(slot);
            if let Some(entry) = entries.get(scope)
                && entry.key == key
                && read_all(core, &entry.watches) == entry.seen
            {
                return Ok(entry.value.clone());
            }
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let watched = watches().map(|watches| {
            let seen = read_all(core, &watches);
            (watches, seen)
        });
        let value = compute()?;
        let mut entries = lock(slot);
        match watched {
            Some((watches, seen)) if self.generation.load(Ordering::SeqCst) == generation => {
                entries.insert(
                    scope.clone(),
                    Entry {
                        key,
                        watches,
                        seen,
                        value: value.clone(),
                    },
                );
            }
            _ => {
                entries.remove(scope);
            }
        }
        Ok(value)
    }
}

fn lock<T>(slot: &Slot<T>) -> MutexGuard<'_, HashMap<SkillScope, Entry<T>>> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}
