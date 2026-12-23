# Rustman

A lightweight, native, local-first desktop API client replacing Postman on Windows, built in **Rust** with **GPUI + `gpui-kit`**.

## Highlights
- **Low footprint & fast startup**: Native GPUI binary with `mimalloc` allocator.
- **Obsidian Glass UI**: Clean dark native interface without memory/CPU telemetry overlays.
- **Local-first storage**: Git-friendly YAML collections & environments (`%APPDATA%\Rustman\workspace`), SQLite WAL history & cookie jar, and Postman v2.1 import.
- **Full API workflow**: Two-way URL ↔ Params sync, Headers/Auth/Body editors, virtualized JSON Response Viewer (folding & search), QuickJS scripting (`rustman.*` / `pm.*`), Command Palette (`Ctrl+K`), Environment Manager, and Code Snippet generation (`cURL`, `Rust`, `JS`, `Python`).

## Build & Run

```powershell
# Run in dev mode
cargo run -p app-ui

# Checks
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace

# Build Windows release & portable zip
cargo build --release -p app-ui
.\scripts\package-windows.ps1
```

## Documentation
- [USER_GUIDE.md](USER_GUIDE.md) — Keyboard shortcuts, Postman import, scripting, and large-response handling.
- [DESIGN_SYSTEM.md](DESIGN_SYSTEM.md) — UI color tokens, typography, and layout spec.
- [AGENTS.md](AGENTS.md) — Engineering contract and architecture rules.
- [PROGRESS.md](PROGRESS.md) — Release history and current project state.
