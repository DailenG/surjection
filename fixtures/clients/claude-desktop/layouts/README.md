# Claude Desktop data folder layouts (Windows)

Each folder is a user profile shaped like a `TempHome` root (`appdata` is
`%APPDATA%`, `localappdata` is `%LOCALAPPDATA%`). Each config file names one
server after the folder it is in, so a test can tell the files apart.

| Layout | What the app does | Surjection writes |
|---|---|---|
| `old` | Store package installed, data in `%APPDATA%\Claude`, `Claude-Data` holds no folder for the package (`[user-data-move] stay_data_in_roaming`; the maintainer's machine, build 19.39161.4.0) | `%APPDATA%\Claude\claude_desktop_config.json` |
| `new` | Fresh Store install 18.57950.2.0: data started outside the package in `Claude-Data\claude_pzs8sxrjxfjjc`; the package's `LocalCache\Roaming\Claude` holds only the `.user-data-left` marker (CD-8 sandbox) | `Claude-Data\claude_pzs8sxrjxfjjc\claude_desktop_config.json` |
| `both` | Moved data next to an old `%APPDATA%\Claude` file and a package copy left behind by the move | the `Claude-Data` file only |
| `msix-localcache` | Older Store build: the virtualized copy in `Packages\Claude_*\LocalCache\Roaming\Claude` next to `%APPDATA%\Claude` | both files, with `msix_dual_write` |
