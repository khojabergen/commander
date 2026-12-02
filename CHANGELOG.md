# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Local sessions: shells on this computer started in a folder with an optional start command, listed by folder in a panel on the left and saved between runs.

## [0.1.0] - 2026-11-23

Initial public release.

### Added

- Saved hosts in groups, signing in with a password, a private key or keyboard-interactive login, with an optional jump host per host.
- Host key checking: a prompt for an unknown or changed host key, with the choice to accept once or remember the key.
- Terminal tabs with xterm.js, quick connect (`user@host:port`), search in the output, snippets, built-in color themes, and font and size settings.
- SFTP with a dual-pane local and remote browser: create folders, rename, delete, and a transfer queue with cancel.
- Local port forwarding rules per host, started and stopped from the Tunnels panel, or started automatically when a terminal or SFTP session to the host connects.
- Key generation (Ed25519 and RSA) and key import from text or a file, with optional passphrases.
- Import of hosts, keys and jump hosts from an OpenSSH config file, with a preview first.
- MySQL, MariaDB and PostgreSQL connections, direct or through SSH on a saved host: browse databases, tables, structure and rows, and insert, edit and delete rows.
- Database structure changes (create and drop database; create, rename, empty and drop table; add, change and drop column), shown as SQL and run only after confirmation.
- Database export to a `.sql` file with `mysqldump` or `pg_dump`, run on the server through SSH or on this computer for a direct connection.
- Vault: passwords, private keys and passphrases encrypted with XChaCha20-Poly1305 under a key kept in the OS keychain (Windows Credential Manager, macOS Keychain), and a recovery screen when that key is missing.
- `commander-mcp`, an MCP server that lets Claude Code and other MCP clients use the saved hosts without seeing any secret: `list_hosts`, `run_command`, `read_file`, `write_file`, `list_dir`, `upload` and `download`.
- MCP approval modes: step by step, where each command, file write and upload waits for Run or Deny in the app's Claude tab, or auto. `COMMANDER_MCP_READ_ONLY=1` blocks the changing calls, and every call is logged to `mcp.log`.
- Windows per-user NSIS installer and an unsigned macOS disk image.

[Unreleased]: https://github.com/khojabergen/commander/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/khojabergen/commander/releases/tag/v0.1.0
