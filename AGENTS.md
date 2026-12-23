# AGENTS.md — Global Engineering Contract (Rustman)

> **MANDATORY**: Read before every task. Execute strictly within the requested task scope. Update `PROGRESS.md` upon completion.

## Product
**Rustman** is a native, local-first desktop API client replacing Postman, built in **Rust** with **GPUI + `gpui-kit`**, targeting **Windows 10/11** first (cross-platform compatible with macOS/Linux).

## Locked Stack (DO NOT Substitute)
- **Language**: Rust (latest stable).
- **UI**: `gpui` + `gpui-kit` (`gpui-component` shadcn-style widgets + Lucide icons).
- **Allocator**: `mimalloc` (`#[global_allocator]` in `app-ui/src/main.rs`) to return freed memory promptly to the OS on Windows.
- **Async / HTTP**: `tokio` (multi-thread), `reqwest` with **`rustls-tls`** (DO NOT use OpenSSL default features).
- **Serialization**: `serde`, `serde_json`, `serde_yaml_ng` (or `serde_yml`).
- **Database**: `rusqlite` (`bundled`, `WAL` mode) for History & Cookie Jar.
- **Scripting**: `rquickjs` (embedded QuickJS — DO NOT embed V8 or Node.js).
- **Highlighting**: Lightweight lazy-initialized syntax highlighter (`syntect` or `tree-sitter`).

## Workspace Architecture

```text
rustman/
├── Cargo.toml                  # Workspace root + optimized [profile.release]
└── crates/
    ├── core-model/             # Shared types: RequestSpec, ResponseData, TimingBreakdown, Environment, Collection
    ├── core-http/              # reqwest + rustls executor, connection pool, cancellation, phase timing
    ├── core-storage/           # Git-friendly YAML collections/envs, {{var}} resolver, SQLite WAL history, Postman v2.1 import
    ├── core-codegen/           # Code snippet generator: cURL, Rust (reqwest), JS (fetch), Python (requests)
    ├── core-script/            # QuickJS sandbox for pre-request & post-response scripts (rustman.* / pm.* alias)
    └── app-ui/                 # Binary crate: GPUI + gpui-kit, Obsidian Glass theme, state & views
```

### Layering Rules
- `core-*` crates **MUST NOT** depend on `gpui` or `gpui-kit`. All business logic MUST be testable via `cargo test -p core-<name>`.
- `app-ui` owns only presentation state, dispatches async work to `core-*` on background executors/tokio, and renders results.

## Hard Constraints
1. **NO MEMORY/RAM/CPU TELEMETRY IN UI**: Never render RAM, CPU, thread counts, or system resource usage anywhere in the UI. Bottom status bar MUST display only: `Workspace: Local · Ready`, `Press Ctrl+K to open command palette`, and encoding/format (`UTF-8 · JSON · Connected`).
2. **Design Fidelity**: Follow `DESIGN_SYSTEM.md` strictly.
3. **Never Block UI Thread**: Run network I/O, disk I/O, large JSON parsing, and QuickJS execution off the UI thread.
4. **Large Payloads**: Avoid cloning multi-MB response bodies. Use `gpui::uniform_list` for virtualized rendering. Spill/truncate previews when response exceeds 2 MB.
5. **Windows Ergonomics**: Use `Ctrl+...` shortcuts on Windows (`Cmd+...` on macOS). Preserve IME compatibility (Vietnamese Telex/VNI via Unikey/EVKey) in text inputs.

## Agent Execution Rules
- **Verify GPUI APIs**: GPUI is pre-1.0. Inspect actual crate versions and docs/source in `Cargo.lock` or cargo registry before writing complex widget code; do not hallucinate APIs.
- **No Runtime Panics**: Never use `unwrap()` or `expect()` on fallible runtime paths. Use `thiserror` / `anyhow` in `core-*` and surface errors gracefully in `app-ui`.
- **Minimize Diffs**: Change only files required for the current request. Do not refactor unrelated working code.
- **Mandatory Verification Gate** before finishing any task:
  1. `cargo fmt --check` (run `cargo fmt` if needed)
  2. `cargo clippy --workspace --all-targets`
  3. `cargo test --workspace`
  4. Update `PROGRESS.md` with status, exact crate versions (if changed), public API summary, and any caveats.
