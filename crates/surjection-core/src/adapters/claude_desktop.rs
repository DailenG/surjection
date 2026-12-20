//! Claude Desktop (`claude-desktop`): SPEC 7.3 and 7.4, Decision 12.
//!
//! User scope only, stdio only (remote servers are Connectors in the app).
//! The app reads `claude_desktop_config.json` from its user data folder;
//! [`user_files`] picks the folder the installed build uses:
//!
//! - Store (MSIX) build that moved its data out of the package: the file in
//!   `%LOCALAPPDATA%\Claude-Data\<package family, lowercased>` (see
//!   [`moved_config`]). Only that file is written.
//! - Otherwise on Windows (the classic installer, or a Store build whose
//!   data stayed in `%APPDATA%`): `%APPDATA%\Claude\claude_desktop_config.json`,
//!   plus the MSIX copy under
//!   `%LOCALAPPDATA%\Packages\Claude_*\LocalCache\Roaming\Claude` when it
//!   exists (both are written, with a warning).
//! - macOS: `~/Library/Application Support/Claude`, best effort.
//!
//! Linux: no target (`not_supported_on_os`). The app reads its file only at
//! launch and spawns servers without a shell, so `npx` is written as
//! `cmd /c npx` on Windows. It starts servers with a fixed list of system
//! variables plus the entry's `env` (V2 CD-8): an `env:` source launched
//! through `surject exec` works on Windows only, where exec reads the user
//! or system variable; on macOS `auto` blocks it.

use std::path::{Path, PathBuf};

use crate::adapters::caps::{Caps, FieldSet, ProjectSemantics, Source, TransportSet};
use crate::adapters::detect::Probe;
use crate::adapters::location::Location;
use crate::adapters::mapper::McpServersJson;
use crate::adapters::spec::{AdapterSpec, ContainerPath, McpSpec, Tier, exact_names};
use crate::env::{Env, Os};
use crate::error::{CoreError, ErrorCode};
use crate::formats::Format;
use crate::fs::Fs;
use crate::model::clients::{ClientPrefs, passthrough_of};

pub const ID: &str = "claude-desktop";

const FILE_NAME: &str = "claude_desktop_config.json";

const PACKAGES: Location = Location::LocalAppData("Packages");

/// The package folders of the Store build. The app knows two package
/// families as its own (`Ar` in `index.pre.js` of build 18.57950.2.0):
/// `Claude_pzs8sxrjxfjjc` and `AnthropicPBC.Claude_fnn82j28hfe8t`.
const PACKAGE_DIRS: [Location; 2] = [
    Location::Glob {
        base: &PACKAGES,
        pattern: "Claude_*",
    },
    Location::Glob {
        base: &PACKAGES,
        pattern: "AnthropicPBC.Claude_*",
    },
];

/// The parent of the data folders the Store build moves its data into
/// (`%LOCALAPPDATA%\<product>-Data`).
const DATA_PARENT: Location = Location::LocalAppData("Claude-Data");

const CONFIG: Location = Location::AppData("Claude/claude_desktop_config.json");

/// The MSIX virtualized copies of [`CONFIG`], one glob per package family.
const MSIX_CONFIGS: [Location; 2] = [
    Location::Glob {
        base: &PACKAGES,
        pattern: "Claude_*/LocalCache/Roaming/Claude/claude_desktop_config.json",
    },
    Location::Glob {
        base: &PACKAGES,
        pattern: "AnthropicPBC.Claude_*/LocalCache/Roaming/Claude/claude_desktop_config.json",
    },
];

/// The file the installed app reads: [`moved_config`] when the Store build
/// moved its data, else [`CONFIG`]. Only checks which folders exist.
fn user_files(
    env: &Env,
    fs: &dyn Fs,
    _prefs: &ClientPrefs,
) -> Result<Vec<(PathBuf, Option<String>)>, CoreError> {
    let file = match moved_config(env, fs) {
        Some(file) => file,
        None => CONFIG.resolve(env, None).ok_or_else(|| {
            CoreError::new(
                ErrorCode::NotSupportedOnOs,
                format!("Claude Desktop has no config path on {}", env.os().as_str()),
            )
        })?,
    };
    Ok(vec![(file, None)])
}

/// The config file of a Store (MSIX) build that moved its user data out of
/// its package, or `None` when no installed package did (the classic
/// installer, macOS, or a Store build still on `%APPDATA%\Claude`).
///
/// From the app code of build 18.57950.2.0 (`.vite/build/index.pre.js` in
/// `app.asar`, minified names of that build). The pre-launch step `Wa`
/// computes the data folder `kr(pt("Claude"), family)`:
/// `%LOCALAPPDATA%\Claude-Data\<family>`, where the family is the package
/// family name taken from the `WindowsApps` folder of `Claude.exe` (`ze`),
/// lowercased (`Dr`, which also requires `^[a-z0-9.-]+_[a-z0-9]+$`). When
/// that folder exists (`Ur` returns `moved`) the app sets `userData` to it
/// (`use_moved`, logged as `[user-data-move] already_moved`), and every
/// later start does the same, without reading `%APPDATA%\Claude` again.
/// The exception is a `.user-data-back.<family>` marker in the package's
/// `LocalCache\Roaming\Claude` (`Di` then answers `occupied` and the app
/// stays). On a Windows that ignores the package's write-virtualization
/// exclusion for `Claude-Data` (Server 2022 per the manifest comment), the
/// folder lands in `Packages\<family>\LocalCache\Local\Claude-Data`; the
/// app then reads it there (`v7`, `S7`, `C7`).
pub fn moved_config(env: &Env, fs: &dyn Fs) -> Option<PathBuf> {
    let parent = DATA_PARENT.resolve(env, None)?;
    PACKAGE_DIRS
        .iter()
        .flat_map(|location| location.expand(env, fs, None))
        .find_map(|package| moved_folder(fs, &parent, &package))
        .map(|folder| folder.join(FILE_NAME))
}

/// The data folder the Store package in `package` moved to, if it did.
fn moved_folder(fs: &dyn Fs, parent: &Path, package: &Path) -> Option<PathBuf> {
    let id = package.file_name()?.to_str()?.to_ascii_lowercase();
    if !is_family_id(&id) {
        return None;
    }
    let back = package
        .join("LocalCache")
        .join("Roaming")
        .join("Claude")
        .join(format!(".user-data-back.{id}"));
    if fs.exists(&back) {
        return None;
    }
    let in_package = package
        .join("LocalCache")
        .join("Local")
        .join("Claude-Data")
        .join(&id);
    [in_package, parent.join(&id)]
        .into_iter()
        .find(|folder| fs.is_dir(folder))
}

/// `^[a-z0-9.-]+_[a-z0-9]+$`, the app's test for a lowercased package
/// family name (`yr`).
fn is_family_id(id: &str) -> bool {
    id.split_once('_').is_some_and(|(name, publisher)| {
        !name.is_empty()
            && !publisher.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
            && publisher
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    })
}

const CAPS: Caps = Caps {
    transports: TransportSet::STDIO,
    env_ref: None,
    env_ref_fields: FieldSet::NONE,
    command_ref: None,
    native_disable: None,
    project_disable: None,
    project_semantics: ProjectSemantics::Unknown,
    precedence: &[Source::User],
    compat_reads: &[],
    trust_gate: None,
    // The app re-serializes the whole file at launch (V1 CD-6).
    rewrites_file_at_runtime: true,
    restart_required: true,
    tool_filter: None,
    windows_shell_shim: true,
    // The macOS list of the app's launch code (build 18.35363.2.0); on
    // Windows `surject exec` reads user and system variables itself.
    fixed_launch_env: Some(&["HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER"]),
    timeouts: &[],
    passthrough_allowlist: passthrough_of(ID),
};

static MAPPER: McpServersJson = McpServersJson {
    caps: &CAPS,
    type_field: false,
    remote_type: false,
    cwd: false,
    http_aliases: &[],
    url_implies_http: false,
    valid_name: |name| !name.is_empty(),
};

pub static SPEC: AdapterSpec = AdapterSpec {
    id: ID,
    display_name: "Claude Desktop",
    tier: Tier::A,
    detect: &[
        Probe::Path(Location::AppData("Claude")),
        // `[verify]` the uninstall `DisplayName` of the Windows installer.
        Probe::UninstallEntry("Claude"),
        Probe::MsixPackage(PACKAGE_DIRS[0]),
        Probe::MsixPackage(PACKAGE_DIRS[1]),
    ],
    mcp: Some(McpSpec {
        oses: &[Os::Windows, Os::MacOs],
        read_only: false,
        user: &[CONFIG],
        user_files: Some(user_files),
        user_mirrors: &MSIX_CONFIGS,
        profiles: None,
        project: &[],
        project_local: &[],
        format: Format::Json,
        skeleton: "",
        container: ContainerPath(&["mcpServers"]),
        project_local_container: ContainerPath(&["mcpServers"]),
        legacy_containers: &[],
        same_name: exact_names,
        replaced_by: &[],
        mapper: &MAPPER,
        caps: CAPS,
        sign_in: crate::adapters::sign_in::CLAUDE_DESKTOP,
    }),
};
