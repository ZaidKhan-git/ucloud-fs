# Contributing to `ucloud-fs`

Thank you for contributing to `ucloud-fs`!

## Development Prerequisites

- **Windows 10 / 11 (`x86_64`)**
- **Rust toolchain** (`x86_64-pc-windows-msvc`) + **Visual Studio Build Tools** (Desktop development with C++ / Windows SDK)
- **Node.js 20+** and **npm**
- **WinFsp Developer SDK** (v2.0+)

## Local Environment Setup

1. **OAuth Credentials (`.env`):**
   - Copy [`.env.example`](.env.example) to `.env` (gitignored) and add your own Google Cloud Console Desktop OAuth credentials (`UCLOUD_GOOGLE_CLIENT_ID` and `UCLOUD_GOOGLE_CLIENT_SECRET`), or supply custom credentials directly in the Command Deck UI / CLI.
   - **Never** commit `.env`, `vault.enc`, `credentials.json`, or `*.token` files.

2. **Build the Frontend (`ui/`):**
   ```powershell
   npm --prefix ui install
   npm --prefix ui run build
   ```
   > Note: `src-tauri` embeds `ui/dist/` at compile time, so run `npm --prefix ui run build` before building the desktop crate.

3. **Run Tests & Build Binaries:**
   ```powershell
   cargo test -p ucloud-fs
   cargo build --release --workspace
   ```

## Pull Request Guidelines

- Keep PRs focused on a single feature or bug fix.
- Add or update unit/integration tests for VFS, routing, sync, or security changes.
- Ensure `npm --prefix ui run build` and `cargo test -p ucloud-fs` pass before opening a PR.
- Update `README.md`, `CHANGELOG.md`, `docs/ARCHITECTURE.md`, or `docs/SRD.md` when changing user-facing behavior or architecture.
