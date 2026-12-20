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
| CD-8 | Pass (app run 2026-12-20), finding: config path | Claude Desktop 18.35363.2.0 (MSIX, Windows), read from its `app.asar` (`.vite/build/index.chunk-DY4kCHeu.js`; minified names are this build's). A `claude_desktop_config.json` server takes the exec lane (no extension) and is spawned with `MIn(Ab(rkn(), t.env, u, {PATH}))`: `rkn()` copies only fixed names from the app's environment (on Windows `APPDATA`, `HOMEDRIVE`, `HOMEPATH`, `LOCALAPPDATA`, `PATH`, `PROCESSOR_ARCHITECTURE`, `SYSTEMDRIVE`, `SYSTEMROOT`, `TEMP`, `USERNAME`, `USERPROFILE`, plus `ComSpec`, `windir`, `PATHEXT`, `TMP`, `ProgramData`, the `ProgramFiles`/`CommonProgramFiles` names, `PUBLIC`, `COMPUTERNAME`, `OS`, `NUMBER_OF_PROCESSORS` and the `PROCESSOR_*` names; on macOS `HOME`, `LOGNAME`, `PATH`, `SHELL`, `TERM`, `USER`), then the entry's `env`, then `PATH`. The config loader expands no `${...}` in `env` (only `${PATH}` inside a `PATH` value). So a user variable never reaches a server, and `surject exec --ref KEY=env:NAME` exits 77 unless exec finds `NAME` elsewhere. The MCP debugging guide says the same in general terms ("inherit only a limited subset of environment variables automatically", https://modelcontextprotocol.io/docs/tools/debugging). Surjection's response (#57): on Windows `surject exec` reads a missing variable as the user, else system, variable; claude-desktop caps `fixed_launch_env` lists the macOS names, so on macOS `auto` blocks an `env:` source for any other variable. App run (2026-12-20): Claude Desktop 18.57950.2.0 (MSIX, sha256 `4b416b9f...1e63`, signer Anthropic, PBC) in Windows Sandbox, signed in by the maintainer; surject 1.6.0 (main 828c2bc), `CD8_TOKEN=cd8-ok` as a user variable only, `surject secrets set CD8_TOKEN --ref env:CD8_TOKEN`, `surject server add cd8 --client claude-desktop --env CD8_TOKEN=${secret:CD8_TOKEN} -- fake-mcp-server.exe serve`. Finding, config path: this build runs with `--user-data-dir=%LOCALAPPDATA%\Claude-Data\claude_pzs8sxrjxfjjc` (main.log `[user-data-move]`), reads `claude_desktop_config.json` there, and logs to `%LOCALAPPDATA%\Claude\logs`. It does not read `%APPDATA%\Claude\claude_desktop_config.json`, the only file Surjection wrote, and creates no MSIX copy (`Packages\Claude_*\LocalCache\Roaming\Claude` holds only a `.user-data-left.claude_pzs8sxrjxfjjc` marker). So after a full restart with Surjection's file alone, cd8 did not start and no `mcp-server-cd8.log` existed. Surjection does not target the new file yet (reported, not fixed here). With Surjection's entry copied unchanged into the Claude-Data file: pass. After a full restart, Settings > Desktop app > Extensions > Local MCP servers showed cd8 Running. `claude.exe` started `surject.exe` (no `CD8_TOKEN` in its environment block), which started `fake-mcp-server.exe` with `CD8_TOKEN=cd8-ok` in its environment block (read from the process PEB), and `mcp-server-cd8.log` shows "Server started and connected successfully" and a `tools/list` answer. Fail: with the user variable removed and a full restart, cd8 showed Failed ("cd8 couldn't start."). All 4 `surject.exe` starts by `claude.exe` exited 77 (`Win32_ProcessStopTrace`), and `mcp-server-cd8.log` records `surject-exec: CD8_TOKEN: missing: environment variable CD8_TOKEN is not set` for each, followed by the app's "Server disconnected" and "Couldn't start for Cowork and Code sessions". Evidence: `%LOCALAPPDATA%\surjection-sbx-cd8\out\` (`probes\08c-pass-datadir.txt`, `09-fail.txt`, `09b-exitcode.txt`, `10-final.txt`, `pass-`/`fail-mcp-server-cd8.log`, `shots\12-pass-local-mcp-servers.png`, `13-fail-local-mcp-servers.png`). |
