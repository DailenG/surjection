# Claude Desktop: gate V1, Windows

CD-3 ran on the maintainer's machine (read-only). The other checks ran in
Windows Sandbox:
- the classic app 3.6556.2, `lib\net45` of the offline Squirrel package
  copied in, since `Update.exe --install` exited 0 there but left no
  `claude.exe`;
- release builds of `loadout`, `fake-mcp-server` and `op-stub`, with
  `vcruntime140.dll` next to them, since the sandbox has no VC++ runtime;
- a wrapper `envdump.cmd` that records each server start.

The app was not signed in. It showed "Get started" and started no MCP
server, not even after a full restart, and wrote nothing to
`%APPDATA%\Claude\logs`. Every check that needs a server to start is
therefore blocked until a run with a signed-in account. The harness is in
`%TEMP%\loadout-v1\sandbox` (`run.ps1`) and can be rerun as is.

Gate V2 (2026-11-22) reran CD-1, CD-4 and CD-5 in Windows Sandbox with the
same app build (3.6556.2, copied app) signed in by the maintainer, Loadout's
current debug build, node 26.13.1 and `envdump.cmd`. Evidence is under
`%TEMP%\loadout-v2\sandbox-results\` (`files\cd-*.json`, `markers\`,
screenshots, `claude-desktop-logs-*`). In this build the servers are listed
under Settings > Desktop app > Extensions > "Local MCP servers", not
Settings > Developer.

| # | Result | Evidence |
|---|---|---|
| CD-1 | Pass (V2) | `loadout server add verify-a --client claude-desktop` wrote `"command": "cmd", "args": ["/c", ...]`; verify-a started at the app's first launch. verify-b, added while the app ran, started only after a full restart (see AP-6). V1: blocked (signed out). |
| CD-2 | Not run | The MSIX package is not installable offline in the sandbox. Package folder name on the maintainer's machine: `Claude_pzs8sxrjxfjjc` (matches `Claude_*`). |
| CD-3 | Pass, note | Classic install: `HKCU\...\Uninstall\AnthropicClaude`, `DisplayName` = `Claude`. MSIX: package `Claude`, family `Claude_pzs8sxrjxfjjc`, version 6.28899.2.0. The same key also holds `Claude Code` (WinGet), so the future registry probe must match `DisplayName` exactly, not as a substring. (The CLI has no registry probe yet, `NoRegistry`.) |
| CD-4 | Pass (V2) | Plain `"command": "npx"` did not connect; the `cmd /c` form Loadout writes started; a full path to a `.cmd` (`envdump.cmd`, no `cmd /c`) also started. So `windows_shell_shim` is needed for a bare `npx` (a `.cmd` shim found through `PATHEXT`), while a full path to a `.cmd` works without it. (The harness labeled this FAIL; the observed outcome is the expected one.) |
| CD-5 | Pass (V2) | An `http` entry written by hand: the local HTTP server got 0 requests and the entry is not listed under Local MCP servers (maintainer's screenshot). Loadout's side (`unsupported_transport`) is covered by the automated tests. |
| CD-6 | Finding | The app rewrites the file at launch, even signed out. It re-serializes the whole file as 2-space JSON with LF, puts each array item on its own line (Loadout's `["/c", ...]` became multi-line), and adds a `preferences` table. It kept our `mcpServers` entries and their values. Loadout's next writes kept `preferences` and the app's formatting outside our entries. The ownership hash is canonical, so reformatting causes no drift. `rewrites_file_at_runtime` is now `true` for claude-desktop. |
| CD-7 | Not run | macOS. |
| CD-8 | Pass (app run 2026-12-20), finding: config path | Claude Desktop 18.35363.2.0 (MSIX, Windows), read from its `app.asar` (`.vite/build/index.chunk-DY4kCHeu.js`; minified names are this build's). A `claude_desktop_config.json` server takes the exec lane (no extension) and is spawned with `MIn(Ab(rkn(), t.env, u, {PATH}))`: `rkn()` copies only fixed names from the app's environment (on Windows `APPDATA`, `HOMEDRIVE`, `HOMEPATH`, `LOCALAPPDATA`, `PATH`, `PROCESSOR_ARCHITECTURE`, `SYSTEMDRIVE`, `SYSTEMROOT`, `TEMP`, `USERNAME`, `USERPROFILE`, plus `ComSpec`, `windir`, `PATHEXT`, `TMP`, `ProgramData`, the `ProgramFiles`/`CommonProgramFiles` names, `PUBLIC`, `COMPUTERNAME`, `OS`, `NUMBER_OF_PROCESSORS` and the `PROCESSOR_*` names; on macOS `HOME`, `LOGNAME`, `PATH`, `SHELL`, `TERM`, `USER`), then the entry's `env`, then `PATH`. The config loader expands no `${...}` in `env` (only `${PATH}` inside a `PATH` value). So a user variable never reaches a server, and `surject exec --ref KEY=env:NAME` exits 77 unless exec finds `NAME` elsewhere. The MCP debugging guide says the same in general terms ("inherit only a limited subset of environment variables automatically", https://modelcontextprotocol.io/docs/tools/debugging). Surjection's response (#57): on Windows `surject exec` reads a missing variable as the user, else system, variable; claude-desktop caps `fixed_launch_env` lists the macOS names, so on macOS `auto` blocks an `env:` source for any other variable. App run (2026-12-20): Claude Desktop 18.57950.2.0 (MSIX, sha256 `4b416b9f...1e63`, signer Anthropic, PBC) in Windows Sandbox, signed in by the maintainer; surject 1.6.0 (main 828c2bc), `CD8_TOKEN=cd8-ok` as a user variable only, `surject secrets set CD8_TOKEN --ref env:CD8_TOKEN`, `surject server add cd8 --client claude-desktop --env CD8_TOKEN=${secret:CD8_TOKEN} -- fake-mcp-server.exe serve`. Finding, config path: this build runs with `--user-data-dir=%LOCALAPPDATA%\Claude-Data\claude_pzs8sxrjxfjjc` (main.log `[user-data-move]`), reads `claude_desktop_config.json` there, and logs to `%LOCALAPPDATA%\Claude\logs`. It does not read `%APPDATA%\Claude\claude_desktop_config.json`, the only file Surjection wrote, and creates no MSIX copy (`Packages\Claude_*\LocalCache\Roaming\Claude` holds only a `.user-data-left.claude_pzs8sxrjxfjjc` marker). So after a full restart with Surjection's file alone, cd8 did not start and no `mcp-server-cd8.log` existed. Surjection did not target the new file then; fixed afterwards, see "Where the app keeps its config" below. With Surjection's entry copied unchanged into the Claude-Data file: pass. After a full restart, Settings > Desktop app > Extensions > Local MCP servers showed cd8 Running. `claude.exe` started `surject.exe` (no `CD8_TOKEN` in its environment block), which started `fake-mcp-server.exe` with `CD8_TOKEN=cd8-ok` in its environment block (read from the process PEB), and `mcp-server-cd8.log` shows "Server started and connected successfully" and a `tools/list` answer. Fail: with the user variable removed and a full restart, cd8 showed Failed ("cd8 couldn't start."). All 4 `surject.exe` starts by `claude.exe` exited 77 (`Win32_ProcessStopTrace`), and `mcp-server-cd8.log` records `surject-exec: CD8_TOKEN: missing: environment variable CD8_TOKEN is not set` for each, followed by the app's "Server disconnected" and "Couldn't start for Cowork and Code sessions". Evidence: `%LOCALAPPDATA%\surjection-sbx-cd8\out\` (`probes\08c-pass-datadir.txt`, `09-fail.txt`, `09b-exitcode.txt`, `10-final.txt`, `pass-`/`fail-mcp-server-cd8.log`, `shots\12-pass-local-mcp-servers.png`, `13-fail-local-mcp-servers.png`). |

## Where the app keeps its config (CD-8 fix, 2026-12-20)

Read from `app.asar` of Claude Desktop 18.57950.2.0 (MSIX, sha256
`4b416b9f...1e63`): `.vite/build/index.pre.js`, the pre-launch script, and
the package's `AppxManifest.xml`. Minified names are this build's.

- **The folder name.** `pt("Claude", env)` is `%LOCALAPPDATA%\Claude-Data`
  (product name plus `-Data`, `dt`). `ze()` takes the package family from
  the `WindowsApps` folder of `Claude.exe` (`Claude_18.57950.2.0_x64__pzs8sxrjxfjjc`
  gives `Claude_pzs8sxrjxfjjc`); `Dr` lowercases it and accepts only
  `^[a-z0-9.-]+_[a-z0-9]+$` (`yr`). `kr` joins them:
  `%LOCALAPPDATA%\Claude-Data\claude_pzs8sxrjxfjjc`. The app lists two
  families as its own (`Ar`): `Claude_pzs8sxrjxfjjc` and
  `AnthropicPBC.Claude_fnn82j28hfe8t`. The manifest excludes
  `$(KnownFolder:LocalAppData)\Claude-Data` from write virtualization, so the
  folder is real, not under `Packages`.
- **When it moves, and how.** `Wa` runs before the app starts, only for the
  MSIX package (`Hr` returns `none` when `M()`, "packaged as MSIX", is
  false, when `CLAUDE_USER_DATA_DIR` is set, and in third-party mode). Its
  source is the package's virtualized copy of the old folder,
  `Packages\<family>\LocalCache\Roaming\Claude` (`T7`), compared with the
  merged `%APPDATA%\Claude` view (`ia`):
  - target folder exists (`Ur` returns `moved`): `use_moved`, logged
    `[user-data-move] already_moved`; `userData` is the target from then on;
  - both empty (a fresh install): `start_outside`, logged `started_outside`;
    the app starts in the target and writes `.user-data-left.<family>` in
    the package copy (the CD-8 sandbox);
  - data only in the package copy, or in both places: `move`. The data is
    copied (`st`, through a `~copying.<family>` folder, then renamed into
    place), not moved; with data in both places the copy reads the merged
    `%APPDATA%\Claude` view, so a `claude_desktop_config.json` there is
    carried along. The old folder keeps its files plus a `.user-data-left`
    marker. On Windows 10 builds (`gr`, below 22000) a two-step rename
    through a helper-made parent folder is used instead;
  - data only in the real `%APPDATA%\Claude` (the package copy is empty):
    `stay_data_in_roaming`, and the app keeps reading `%APPDATA%\Claude`.
    This is the maintainer's machine (MSIX 19.39161.4.0; its main.log says
    `stay_data_in_roaming`, and `Claude-Data` is empty).
- **Is the old path read again?** No. Once the target exists, every start
  takes `use_moved` without reading `%APPDATA%\Claude` or the package copy,
  except for markers: a `.user-data-back.<family>` file in the package copy
  makes `Di` answer `occupied`, and the app stays.
- **The config file.** `g7`, `Z9`, `Q9` and `$9` read
  `join(app.getPath("userData"), "claude_desktop_config.json")` (`ao`). On a
  Windows that ignores the manifest exclusion (Server 2022, per the manifest
  comment), `v7`/`S7`/`C7` point to the copy under
  `Packages\<family>\LocalCache\Local\Claude-Data\<family>` when it exists.
- **Other installs.** The classic (Squirrel) Windows app and macOS are not
  MSIX, so `Hr` returns `none` and `userData` stays Electron's default:
  `%APPDATA%\Claude` and `~/Library/Application Support/Claude`. Third-party
  (managed) mode uses `%LOCALAPPDATA%\Claude-3p` on Windows and
  `<userData>-3p` elsewhere (`oo`); Surjection does not target that mode.

Surjection's response: the claude-desktop adapter writes
`%LOCALAPPDATA%\Claude-Data\<family>\claude_desktop_config.json` when that
folder exists for an installed `Claude_*` or `AnthropicPBC.Claude_*`
package (and no `.user-data-back` marker is there), else `%APPDATA%\Claude`
plus the `LocalCache\Roaming` copy when it exists. It checks on every apply,
so a move the app makes later is picked up by the next apply; entries the
copy carried over are adopted, not duplicated. The Tools page and
`surject doctor --report` show the file in use.

Sandbox run with the fix (2026-12-20): the same MSIX, a release build of
this change (surject 1.6.0 plus the fix), harness `fix.wsb` in
`%LOCALAPPDATA%\surjection-sbx-cd8`, evidence in `out-fix\`.

| Step | Result | Evidence |
|---|---|---|
| Fresh install, signed out | `started_outside`; every `Claude.exe` runs with `--user-data-dir=%LOCALAPPDATA%\Claude-Data\claude_pzs8sxrjxfjjc`; no `%APPDATA%\Claude` | `probes\01-install.txt` |
| `surject server add cdfix --client claude-desktop` | wrote the `Claude-Data` file (`+1`), `status` lists that file, `doctor --report` names `%LOCALAPPDATA%/Claude-Data/***/claude_desktop_config.json` (the family id masked); `%APPDATA%\Claude` still absent | `probes\02-surject.txt`, `config-after-add-claude-data.json` |
| Full restart, signed out | `already_moved`; the app rewrote the file and kept `cdfix` | `probes\03-restart.txt` |
| Signed in by the maintainer: `surject server add cd8 --env CD8_TOKEN=${secret:CD8_TOKEN}` (user variable `CD8_TOKEN=cd8-ok`), full restart | the entry this build wrote (no copy) started: Local MCP servers shows cd8 Running; `fake-mcp-server.exe` under `surject.exe` (under `claude.exe`) holds `CD8_TOKEN=cd8-ok` in its PEB, `surject.exe` holds none; `mcp-server-cd8.log`: "Server started and connected successfully" and a `tools/list` answer | `probes\04-cd8.txt`, `pass-mcp-server-cd8.log`, `pass-mcp.log`, `shots\10-pass-local-mcp-servers.png`, `shots\11-pass-cd8-running.png` |

Not run in the sandbox: a Store install that moves existing data on update
(covered by the adapter and apply tests with fixtures), Windows 10's
two-step move, and the `LocalCache\Local` case.
