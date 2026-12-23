# DESIGN_SYSTEM.md — Obsidian Glass UI Spec (Rustman)

> **Status**: Living UI design specification for all future UI changes and bug fixes (initial 8-phase build is complete; do not treat this as part of a phased execution plan).

> **HARD RULE**: Do NOT display any RAM/memory/CPU readout anywhere in the UI.

## 1. Color Tokens
Use 3-tier solid surface elevation + 1px hairline borders instead of heavy per-node blur filters to keep GPU/RAM usage minimal on Windows.

| Token | Value | Usage |
| :--- | :--- | :--- |
| `bg.canvas` | `#0B0D12` | Root window background (optional Windows 11 dark titlebar/Mica) |
| `bg.surface` | `#11141C` | Left sidebar, Request / Response / Drawer panels |
| `bg.elevated` | `#171B26` | Command Palette modal, dropdowns, focused URL bar, popovers |
| `bg.hover` | `#1D2230` | Row hover, sidebar item hover, secondary button hover |
| `border.hairline` | `rgba(255, 255, 255, 0.08)` | 1px panel dividers, table rows, default input borders |
| `border.focus` | `rgba(56, 189, 248, 0.55)` | Active tab outline, focused input, Command Palette ring |
| `text.primary` | `#F1F5F9` | Headings, URLs, primary key/value text |
| `text.secondary` | `#94A3B8` | Inactive tabs, descriptions, labels |
| `text.muted` | `#64748B` | Placeholders, line numbers, shortcut hints |
| `accent.cyan` | `#22D3EE` | Active toggle switches, tab indicators, focus accents |
| `accent.indigo` | `#6366F1` | Gradient stop paired with `accent.cyan` for **Send** button |
| `status.success` | `#10B981` | `GET`, `200 OK`, `201 Created`, `[PASS]`, ready dot |
| `status.warning` | `#F59E0B` | `POST`, `3xx` / `4xx` badges |
| `status.danger` | `#EF4444` | `DELETE`, `5xx`, `[FAIL]` badges |
| `status.info` | `#818CF8` | `PUT` / `PATCH` badges |

### Syntax Highlighting (JSON / JS / cURL)
- Keys: `#7DD3FC`
- Strings: `#86EFAC`
- Numbers / Booleans: `#FDBA74`
- Null / Punctuation: `#94A3B8`
- Comments: `#64748B` (italic)

## 2. Typography
- **UI Sans**: `Segoe UI Variable` / `Inter` (system sans fallback) — Titles `13px` SemiBold, Body/Tabs `12.5–13px`, Micro/Status/Badges `11–11.5px` Medium.
- **Code Mono**: `JetBrains Mono` / `Cascadia Code` (fallback `Consolas`) — URL bar `13px`, Editors/Snippets/JSON `12.5px` (`line-height: 1.55`).

## 3. Layout Geometry
1. **Top Titlebar & Tab Strip (`44px`)**
   - Left: Rust gear icon + `RUSTMAN` + `v1.0.0` badge.
   - Center: Floating rounded tabs (`GET /notifications`, `POST /auth`, ...) + `+` button. Active tab gets cyan outline + indicator dot.
   - Right: Environment selector (`● Production`), quick Auth pill, `Ctrl+K` trigger, native window controls.
2. **Left Sidebar (`240px`, resizable & collapsible)**
   - Segmented switcher: `Collections` | `Environments` | `History`.
   - Collapsible collection tree with color-coded method prefixes (`[GET]`, `[POST]`, `[DELETE]`).
   - Footer: active environment pill + Settings button.
3. **Command URL Bar (`48px`, centered above workspace)**
   - Rounded (`8px`, `bg.elevated`) container: colored Method dropdown + URL input (`{{var}}` highlighted) + active params count chip + gradient **Send** button (`Ctrl+Enter`).
4. **Main Resizable Split**
   - **Center Column (~62–68% when drawer open, 100% when collapsed)**
     - *Top*: Request Editor (`Params`, `Headers`, `Authorization`, `Body (JSON)`, `Scripts`, `Settings`). Key-Value tables use **cyan toggle switches** instead of checkboxes.
     - *Bottom*: Response Viewer with status badge (`200 OK · 42 ms · 4.5 KB`), optional timing chips (`DNS`, `TCP`, `TLS`, `TTFB`), and tabs (`Body`, `Headers`, `Cookies`, `Test Results`, `Timing`).
   - **Right Drawer (~32–38%, collapsible)**
     - Hosts **Code Snippet** (`cURL`, `Rust`, `JS`, `Python`), **Post-response Script**, or **Environment Variables**.
5. **Bottom Status Bar (`26px`) — NO MEMORY METRICS**
   - Left: Emerald dot + `Workspace: Local · Ready` (or `Sending...`).
   - Center: `Press Ctrl+K to open command palette`.
   - Right: `UTF-8 · JSON · Connected`.

## 4. `gpui-kit` Mapping
- Panels: Resizable split panel group (persist split ratios in local state).
- Tables (`Params`, `Headers`, `Env`): Flex rows or `gpui-kit` Table with `Switch` + `Input`.
- Response JSON: MUST use `gpui::uniform_list` for virtualized scrolling.
- Overlays: Modal layer (`rgba(0, 0, 0, 0.55)` backdrop) for `Ctrl+K` Command Palette.
