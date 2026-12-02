<div align="center">
  <img src="src-tauri/icons/128x128.png" width="96" alt="Commander icon">
  <h1>Commander</h1>
  <p>A local-first SSH client for Windows and macOS: terminals, SFTP, tunnels, a MySQL and PostgreSQL viewer, and a Claude Code bridge that never hands over a password.</p>
  <p>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
    <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS-lightgrey" alt="Platforms: Windows and macOS">
    <img src="https://img.shields.io/badge/Rust-2024_edition-b7410e?logo=rust&logoColor=white" alt="Rust">
    <img src="https://img.shields.io/badge/Tauri-2-24c8db?logo=tauri&logoColor=white" alt="Tauri 2">
    <img src="https://img.shields.io/badge/Vue-3-42b883?logo=vuedotjs&logoColor=white" alt="Vue 3">
    <a href="https://github.com/khojabergen/commander/actions/workflows/ci.yml"><img src="https://github.com/khojabergen/commander/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  </p>
  <p><a href="#install">Install</a> · <a href="#connect-claude-code">Connect Claude Code</a> · <a href="#build-from-source">Build from source</a></p>
</div>

![Commander's Hosts view with saved hosts, groups and quick connect](docs/screenshots/hosts.png)

## Why Commander

Commander is a desktop SSH client in the spirit of Termius that keeps everything on your computer: no account, no cloud sync, no telemetry. Hosts, keys, snippets and settings live in one SQLite file, and the passwords, private keys and passphrases in it are encrypted (XChaCha20-Poly1305) with a key that stays in Windows Credential Manager or the macOS Keychain. Rust does the networking, crypto and storage; the window is Tauri 2 with a Vue 3 frontend and xterm.js terminals.

## Features

### Hosts, groups and jump hosts

- Saved hosts with address, port, user, a color, and password or key auth; a password can be stored or asked for each time. Flat groups with their own colors, and a search over name, address and user.
- **Jump hosts**: reach a host through another saved host. The jump host's key is checked and it signs in the same way first. One hop; a jump host cannot have its own jump host.
- **Quick connect**: type `user@host` or `user@host:port` (IPv6 in brackets) to connect without saving a host.
- **Host keys** are checked on every connection and kept in Commander's database. An unknown key shows its fingerprint with **Accept once** or **Accept and remember**; a changed key is shown next to the stored one and needs an explicit **Replace stored key**.
- A password, key passphrase or keyboard-interactive question that is not stored is asked for when the server wants it.

### Terminal

![A terminal tab connected to a server](docs/screenshots/terminal.png)

- Tabs for terminals, SFTP, databases and Claude Code activity, with a **Reconnect** button when a session ends.
- xterm.js with the WebGL renderer, clickable links, find in scrollback, and a right-click menu for copy, paste and snippets.
- One click from a terminal tab opens SFTP to the same host.

| Action | Windows | macOS |
|---|---|---|
| Quick connect | `Ctrl+Shift+K` | `⌘K` |
| Close tab | `Ctrl+Shift+W` | `⌘W` |
| Next / previous tab | `Ctrl+Tab` / `Ctrl+Shift+Tab` | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| Find in terminal | `Ctrl+Shift+F` | `⌘⇧F` |
| Run a snippet | `Ctrl+Shift+S` | `⌘⇧S` |
| Copy / paste | `Ctrl+C` (with a selection) / `Ctrl+V` | `⌘C` / `⌘V` |

Without a selection, `Ctrl+C` goes to the remote program as usual.

### Local sessions

- A panel on the left lists shells on this computer, grouped by the folder they run in. Pick a folder, give the session a name and an optional start command (for example `claude`), and it opens in the same terminal as an SSH session, with the same themes, find, copy, paste and snippets.
- The start command is typed into your shell (PowerShell on Windows, your login shell on macOS), so the shell stays when the command exits. A folder can have several sessions.
- Sessions keep running while you work in other tabs and views. They are saved: after Commander restarts they are listed as stopped and start again with a click.
- While a local session is in front, the next and previous tab shortcuts move between local sessions, and close tab stops the one in front.

### Themes

![Terminal theme settings with the built-in themes and a live preview](docs/screenshots/themes.png)

- Ten built-in terminal themes: Panel (the default), Dracula, Nord, One Dark, Tokyo Night, Gruvbox Dark, Solarized Dark, Solarized Light, GitHub Light and Monokai.
- **Copy** any theme to make your own, then rename it and edit its background, text, cursor, selection and 16 ANSI colors.
- Font (IBM Plex Mono is bundled, any installed font works), font size, line height, cursor style and blink, scrollback. Changes apply to every open terminal at once, with a live preview in Settings.

### Snippets

- Save named commands. `Ctrl+Shift+S` (`⌘⇧S`) opens a searchable picker that types the snippet into the active terminal and presses Enter.
- **Run snippet** on a host in the host list uses that host's open terminal, or opens one.
- The terminal's right-click menu pastes a snippet without running it.

### SFTP

![The SFTP view with the local and remote panes and the transfer queue](docs/screenshots/sftp.png)

- Two panes: this computer on one side, the host on the other. Each SFTP tab has its own SSH connection.
- Browse, show hidden files, create folders, rename and delete on either side.
- Drop files from your file manager onto the remote pane to upload them, or right-click a selection to upload or download it. Whole directory trees work.
- A transfer queue runs two transfers at a time with progress and cancel. Files are written as `<name>.part` next to the destination and renamed once complete, so a cancelled transfer never leaves a half-written file under the real name.

### Port forwarding

- Local forwarding rules (like `ssh -L`) per host, edited in the host's settings: a bind address and port on this computer, and a target host and port as the server sees it.
- **Auto start** brings a rule up when a terminal or SFTP session to its host connects.
- The status bar counts active tunnels and opens the **Tunnels** panel, where each rule shows its state and open connections and can be started or stopped.
- Each host's rules share one dedicated SSH connection, separate from its terminals.

### Keys and `~/.ssh/config` import

- **Keychain**: generate an ed25519 or 4096-bit RSA key, or import an ed25519, RSA or ECDSA private key from a file or pasted text. A passphrase, if any, is stored encrypted with the key. Copy the public key with one click.
- **Import** from `~/.ssh/config`: a preview lists each concrete `Host` alias, and each one you pick becomes a saved host with its `HostName`, `User` and `Port`. The first `IdentityFile` is imported into the keychain (an already stored key with the same fingerprint is reused), and the first hop of `ProxyJump` becomes the jump host when it names a saved or imported host. Wildcard patterns, `Match` blocks and `Include` are skipped, and so are aliases that a saved host already has as its name.

### Databases

![A database tab browsing a table, with the databases and tables on the left](docs/screenshots/databases.png)

A viewer and editor for **MySQL / MariaDB** and **PostgreSQL**.

- **Connect** through a saved SSH host (Commander opens the tunnel) or directly. Through SSH, a MySQL connection with no endpoint set tries `127.0.0.1:3306` and then the server's MySQL socket at the usual paths; a socket path can also be set by hand.
- **Browse** databases and tables (PostgreSQL tables grouped by schema), page through rows, sort by any column, filter per column, refresh every 5 seconds if you like, and follow a foreign key to the row it points to and back.
- **Edit** rows: add, change and delete. Each write runs in one transaction that commits only when every statement hit exactly one row, picked by the table's key. A table without a primary or unique key cannot be edited.
- **Change structure**: create and drop databases; create, rename, empty and drop tables; add, change and drop columns. Commander builds the SQL itself and shows it before it runs. Dropping a database asks you to type its name, and so does dropping or emptying a table on a connection through SSH.
- **Export** a database to a `.sql` file on this computer with the database's own tool, `mysqldump` or `pg_dump`: on the server for connections through SSH, on this computer for direct ones. The file is kept only if the dump checks out: exit status, the tool's completion footer, the expected tables and views, and through SSH the SHA-256 of the download against the server's copy. On this computer, Commander finds the tools on `PATH` and in the usual install folders, or in a folder set in Settings → Databases.

### Claude Code integration

![A Claude tab in Commander waiting for Run or Deny on a command](docs/screenshots/claude.png)

`commander-mcp` is an MCP server that ships with the app. It lets Claude Code, or any MCP client, run commands and move files on your saved hosts. It opens Commander's database and vault key itself and signs in with the stored passwords and keys, so the agent works with host names and ids only: no tool result contains a stored password, key or passphrase.

```
Claude Code ── MCP over stdio ──> commander-mcp ── SSH / SFTP ──> your hosts
                                     │ reads commander.db and the vault key
                                     └── 127.0.0.1 + token ──> Commander window
                                                               (live view, Run / Deny / Stop)
```

| Tool | What it does | Waits for approval in Step by step |
|---|---|---|
| `list_hosts` | Saved hosts: id, name, user, address, port, group. Never passwords or keys. | No |
| `run_command` | One non-interactive command (no TTY). Returns stdout, stderr and the exit code, each stream capped at 1 MB. After `timeout_sec` (60 s by default) the command gets TERM and the call ends. | Yes |
| `read_file` | Reads a text file over SFTP: 256 KiB by default, at most 1 MiB. | No |
| `write_file` | Creates or replaces a text file over SFTP. | Yes |
| `list_dir` | Lists a remote directory. | No |
| `upload` | Copies a file or a whole directory from this computer to the host. | Yes |
| `download` | Copies a file or a whole directory from the host to this computer. | No |

How you stay in control:

- **Step by step** (the default): every `run_command`, `write_file` and `upload` comes with Claude's explanation of what it does and why, and waits in Commander for **Run** or **Deny**. A Deny can carry a note that goes back to Claude. A call nobody answers within 10 minutes fails. While Commander is closed these calls are refused; the reading tools still work.
- **Auto**: calls run at once and are only shown. Switch modes in Settings → Claude Code or in the header of a Claude tab.
- **Live view**: while Commander is open, each call on a host appears in a `Claude · <host>` tab with its command or path, and `run_command` output as it arrives. **Stop** ends a running call, except `write_file`, which always runs to the end so Stop never leaves a file half written.
- **Read-only mode**: with `COMMANDER_MCP_READ_ONLY=1` in the server's environment, `run_command`, `write_file` and `upload` are refused in any mode.
- **Host keys**: the server never answers host key questions. A host whose key is not trusted yet fails with a message; connect to it once from the app to trust it. A host with no stored password or key fails the same way.
- **Call log**: every call appends one line to `mcp.log` with the time, tool, host, duration and outcome. Arguments and output are never logged.

## Install

Installers are attached to each version on the [Releases page](https://github.com/khojabergen/commander/releases) once it is published:

- **Windows (x64)**: a setup `.exe`. It installs for the current user into `%LOCALAPPDATA%\Commander` and needs no admin rights.
- **macOS (Apple silicon)**: a `.dmg`.

There is no Intel Mac build; on an Intel Mac, [build from source](#build-from-source). Linux is not supported. There is no auto-update: to upgrade, download the new installer.

The builds are not code-signed, so the first launch needs one extra step:

- **Windows**: SmartScreen shows "Windows protected your PC". Click **More info**, then **Run anyway**.
- **macOS**: Gatekeeper refuses to open an app from an unidentified developer. Open **System Settings → Privacy & Security**, find the message about Commander near the bottom, click **Open Anyway** and confirm. On macOS 14 and earlier, Control-click the app and choose **Open** instead. If macOS says the app "is damaged and can't be opened", clear the download quarantine flag and open it again:

  ```bash
  xattr -dr com.apple.quarantine /Applications/Commander.app
  ```

Before installing an upgrade, quit Commander and any Claude Code session using `commander-mcp`, otherwise the installer cannot replace the running files.

## Connect Claude Code

Settings → Claude Code in the app shows the exact path and a copy button. With the default Windows install:

```bash
claude mcp add commander -- "%LOCALAPPDATA%\Commander\commander-mcp.exe"
```

Expand `%LOCALAPPDATA%` to the full path if your shell does not. On macOS the server sits inside the app bundle:

```bash
claude mcp add commander -- "/Applications/Commander.app/Contents/MacOS/commander-mcp"
```

Set `COMMANDER_MCP_READ_ONLY=1` in the server's environment to block `run_command`, `write_file` and `upload`. With Claude Code:

```bash
claude mcp add commander -e COMMANDER_MCP_READ_ONLY=1 -- "/Applications/Commander.app/Contents/MacOS/commander-mcp"
```

Other MCP clients take the same server in their JSON config. Settings shows the `mcpServers` entry with your path filled in; add `env` for read-only mode:

```json
{ "mcpServers": { "commander": { "command": "/path/to/commander-mcp", "env": { "COMMANDER_MCP_READ_ONLY": "1" } } } }
```

The server never answers host key questions: connect to a host once from the app to trust it.

## Where data lives

| | Windows | macOS |
|---|---|---|
| Database (`commander.db`) and MCP call log (`mcp.log`) | `%APPDATA%\commander\Commander\data\` | `~/Library/Application Support/com.commander.Commander/` |
| Vault key | Windows Credential Manager, generic credential `vault-data-key.commander` | Keychain, service `commander`, account `vault-data-key` |

Passwords, private keys and passphrases are stored in the database encrypted with the vault key. Neither is useful without the other.

While the app runs it also writes `mcp-live.json` to the same folder: the local port and a random token that `commander-mcp` uses to reach the window for the live view and approvals. The window listens on 127.0.0.1 only and removes the file when it quits.

## Reset the vault

If the vault key disappears from the keychain (system reinstall, profile reset), Commander opens a recovery screen instead of creating a new key silently. Restore the keychain entry and restart, or type `RESET` and choose **Start fresh**: it deletes every saved password, key and passphrase and creates a new key. Hosts, groups, database connections, tunnels, snippets, local sessions and known host keys stay.

To wipe everything, quit Commander, delete the data folder above, and remove the key:

```bash
cmdkey /delete:vault-data-key.commander
security delete-generic-password -s commander -a vault-data-key
```

The first line is for Windows, the second for macOS.

## Build from source

Needs Rust (stable, MSVC toolchain on Windows), Node 20.19+ or 22.12+, and on Windows the WebView2 runtime. See the [Tauri prerequisites](https://tauri.app/start/prerequisites/) for the platform tools.

### Run in development

```bash
npm install
npm run tauri dev
```

Each start builds `commander-mcp` in release mode when its code changed and copies it to `src-tauri/binaries/` (the sidecar the Tauri build expects); the first time takes a minute or two. Plain `cargo build`, `cargo clippy` or `cargo test` need that file too; create it once with `node scripts/sidecar.mjs`.

The development build uses the same database and vault key as an installed Commander.

### Checks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build
```

The MySQL and PostgreSQL integration tests skip unless their environment variables are set. [CONTRIBUTING.md](CONTRIBUTING.md#database-integration-tests) lists them and the test account they expect.

### Build the installer

```bash
npm run tauri -- build
```

This builds `commander-mcp` and the frontend, bundles the MCP server next to the app, and writes:

- Windows: `target/release/bundle/nsis/Commander_0.1.0_x64-setup.exe` (per-user install, no admin rights)
- macOS: `target/release/bundle/dmg/Commander_0.1.0_<arch>.dmg` (unsigned; build it on a Mac)

## Project layout

| Path | What it is |
|---|---|
| `crates/core` | `commander-core`: SSH sessions and port forwarding (russh), local shells (portable-pty), SFTP and the transfer queue, SQLite storage and migrations, the vault, the MySQL and PostgreSQL clients and their export, `~/.ssh/config` import. No Tauri dependency, so it is tested on its own. |
| `crates/mcp` | `commander-mcp`: the MCP server on stdio (rmcp) and its side of the live link to the window. |
| `src-tauri` | The Tauri app: commands that wrap the core, session events, and the listener for the live view. |
| `src` | The Vue 3 frontend: views, Pinia stores, xterm.js terminals, themes and shortcuts. |
| `scripts/sidecar.mjs` | Builds `commander-mcp` and copies it where the Tauri bundle expects it. |

## Contributing

Bug reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Security

See [SECURITY.md](SECURITY.md) for how to report a vulnerability.

## License

[MIT](LICENSE)
