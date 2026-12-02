# Contributing

Bug reports, fixes and small improvements are welcome. For a larger change, open an issue first so the approach is agreed on before you spend time on it.

## Prerequisites

- Rust stable (on Windows, the MSVC toolchain)
- Node 20.19+ or 22.12+ (CI uses Node 22)
- Windows: the WebView2 runtime, which Windows 11 already has
- macOS: the Xcode Command Line Tools

## Run in development

```bash
npm install
npm run tauri dev
```

Each start rebuilds the `commander-mcp` sidecar in release mode when its code changed and copies it to `src-tauri/binaries/`. Plain `cargo build`, `cargo clippy` and `cargo test` also need that file; create it once with:

```bash
node scripts/sidecar.mjs
```

A development build uses the same data folder and keychain entry as an installed Commander (see "Where data lives" in the README). Use hosts you can afford to break while testing.

## Checks

All four must pass before a pull request is merged. CI runs them on Windows and macOS.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run build
```

`cargo test` needs no network, database or keychain: the SSH and SFTP tests run against an in-process server on 127.0.0.1, and the vault tests use a mock keychain entry. The local shell test starts your own shell (PowerShell on Windows, your login shell on macOS) with your profile and types one command into it.

## Database integration tests

The MySQL and PostgreSQL integration tests are skipped unless these variables are set:

| Variable | Value | Runs |
|---|---|---|
| `COMMANDER_TEST_MYSQL` | `mysql://commander_test:PASSWORD@127.0.0.1:3306` | MySQL tests (MySQL 8 or newer) |
| `COMMANDER_TEST_MYSQL_TOOLS` | a folder with `mysqldump` and `mysql` | MySQL export tests, with `COMMANDER_TEST_MYSQL` set |
| `COMMANDER_TEST_PG` | `postgres://commander_test:PASSWORD@127.0.0.1:5432/postgres` | PostgreSQL tests (PostgreSQL 13 or newer) |
| `COMMANDER_TEST_PG_TOOLS` | a folder with `pg_dump` and `psql` | PostgreSQL export tests, with `COMMANDER_TEST_PG` set |

The account must be named `commander_test` and be allowed to create and drop databases: the tests create and drop scratch databases whose names start with `commander_test_`. Point them at a throwaway server, never at one that holds data you care about.

## Pull requests

- Keep each pull request small and about one thing. Unrelated cleanups go in their own pull request.
- All four checks pass, locally and in CI.
- Add a test when you change behaviour that matters: connections, host keys, the vault, transfers, database edits.
- Say in the description what changed and how you checked it, including the platform you tried it on.
- Never put real hostnames, IP addresses, keys or passwords in code, tests or screenshots. Use `example.com` and the documentation ranges `192.0.2.0/24`, `198.51.100.0/24` and `203.0.113.0/24`.

## License

Commander is released under the MIT License. By opening a pull request you agree that your contribution is licensed under the same terms.
