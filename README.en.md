# mcsrv-tui

[日本語](README.md) | English

A terminal UI with vim-style key bindings for managing a Minecraft server directory (Rust + ratatui).
Update and enable/disable mods and plugins, edit `server.properties`, read logs, back up worlds,
and start the server with a console, all in one screen with tabs.

The detailed documents under [docs/](docs/README.md) are written in Japanese.

```text
 1   2:MOD   3   4   5   6   7   8   9
┌ mods: …/server/mods ─ filter:All sort:Name ── MC ? / Fabric (auto-detected) ┐
│       Name               Version      Update         Src File               │
│▶ ●    Fabric API         0.92.0       -              -   fabric-api-0.92.0.…│
│  ●    Lithium            0.11.2       -              -   lithium-0.11.2.jar │
│  ○    Sodium             0.5.8        -              -   sodium-0.5.8.jar.d…│
└ Offline (not checking) ───────── 3 total | enabled 2 | disabled 1 | updates 0 ┘
Space:toggle V:visual U:update F:filter :h help       gt/Tab:next tab      1/3
```

## Install

With [Rust](https://rustup.rs/) 1.85 or later:

```sh
cargo install --git https://github.com/okonomiyak/mcmods-tui --locked
```

Prebuilt Linux binaries (x86_64 / ARM64) are on the
[Releases](https://github.com/okonomiyak/mcmods-tui/releases) page. Extract the archive and put
`mcsrv-tui` somewhere on your `PATH` ([details, in Japanese](docs/install.md)).

To register a local checkout as the development command `mcsrv-tui-dev`, run
`scripts/dev-install.sh` (on Windows, `scripts\dev-install.ps1`).

## Start

```sh
mcsrv-tui --lang en ~/server        # open a server directory (default: current directory)
mcsrv-tui --lang en ~/server/mods   # open only the mod list
mcsrv-tui --offline ~/server        # no update checks
```

`--help` lists all options.

## Tabs

| Tab | What it does |
| --- | --- |
| Overview | Server type and version, sizes, EULA, running state, reachability check |
| MOD / Plugins | Check and apply updates, enable/disable, delete, export |
| Settings | Edit `server.properties` as a table |
| Logs | Follow the log, open old logs, upload to mclo.gs |
| Worlds | List, back up and restore worlds, datapacks |
| Players | Whitelist, operators, bans |
| Config | Browse mod config files and open them in an editor |
| Server | Start and stop, console, command completion |
| Modrinth | Search and install |

Servers run by systemd are supported too ([docs/systemd.md](docs/systemd.md)).

## Keys

| Key | Action |
| --- | --- |
| `gt` / `Tab`, `gT`, `3gt` | Next / previous / third tab |
| `j` `k`, `gg` `G` | Move |
| `/`, `n` `N` | Search, next / previous match |
| `Space` / `Enter` | Select (enable/disable a mod) |
| `V` | Visual selection |
| `u` | Undo |
| `U` | Apply mod updates (on Logs and Server: upload to mclo.gs) |
| `dd` | Delete (asks first) |
| `r` | Reload |
| `:h` / `F1` | Keys of the current tab |
| `:wget <url>` | Download a file |
| `:q` | Quit |

## Languages

Japanese (default) and English. Switch with `:lang en` (remembered) or `--lang en`.
The OS locale is not used. A [Lua config file](docs/lua.md) can also remap keys and change strings.

## More

- [Documentation](docs/README.md) (Japanese)
- [Add-ons](docs/addons.md) (Japanese): add commands and tabs in Lua, for example
  `mcsrv-tui --install-addon kubejs`. Add-ons run as trusted code. Examples are in
  [examples/addons/](examples/addons/).

## License

MIT. See [LICENSE](LICENSE).
