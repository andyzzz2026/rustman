# Rustman User Guide

**Rustman** is a lightweight, local-first desktop API client built with Rust and GPUI for Windows 10/11. All collections, environments, and history stay on your machine—no cloud account required.

---

## Quick Start

1. Run `rustman.exe` from the portable archive (no installer or console window).
2. On first launch, Rustman seeds a starter **Getting Started** collection and two environments (`Production` and `Local Dev`).
3. Select a request in the left sidebar or press `Ctrl+T` to open a scratch tab.
4. Click **Send** (or press `Ctrl+Enter`) to execute the request.

---

## Keyboard Shortcuts

| Action | Shortcut |
|---|---|
| Send request | `Ctrl+Enter` |
| Save request to YAML | `Ctrl+S` |
| New request tab | `Ctrl+T` |
| Close active tab | `Ctrl+W` |
| Open Command Palette | `Ctrl+K` |
| Search in response body | `Ctrl+F` |

---

## Importing from Postman (v2.1)

1. Open the left **Collections** sidebar.
2. Right-click a collection (or open the Command Palette with `Ctrl+K`) and select **Import Postman Collection**.
3. Pick any Postman v2.1 **Collection JSON** or **Environment JSON** file.
4. Rustman converts folders, requests, headers, query parameters, auth, raw/form bodies, and scripts into local YAML files.

---

## Local Data Layout

All data is stored in:

```text
%APPDATA%\Rustman\workspace\
├── collections\          # Git-friendly YAML collections & per-request files
├── environments\         # YAML environments (with secret masking flag)
├── rustman.db            # SQLite (WAL mode) history & cookie jar
└── session.json          # Open tabs & sidebar/drawer layout state
```

You can put `collections\` and `environments\` under Git version control to share API definitions with your team.

---

## Environments & Variable Interpolation

Use `{{variableName}}` in URLs, query parameters, headers, authorization fields, and request bodies.

Built-in dynamic variables:
- `{{$timestamp}}` — current Unix timestamp (seconds)
- `{{$guid}}` — random UUID v4
- `{{$randomInt}}` — random integer

Switch the active environment from the top bar dropdown, or manage variables directly in the right **Environment** drawer (supports `String`, `Secret`, `Number`, and `Boolean` with eye/mask toggle for secrets).

---

## Pre-request & Post-response Scripts

Rustman runs scripts in an embedded QuickJS sandbox (off the UI thread) with both `rustman.*` and Postman-compatible `pm.*` APIs:

```javascript
// Post-response test example
pm.test("Status is 200", () => {
    pm.response.to.have.status(200);
});

const data = pm.response.json();
pm.environment.set("lastToken", data.token);
console.log("Saved token");
```

Script safety limits: 2 s execution timeout, 16 MiB memory ceiling.

---

## Large Responses (> 2 MB)

When a response exceeds **2 MB**, Rustman streams the full payload to a temporary file and renders a bounded preview so memory usage stays low. Use **Save to File** in the response header bar to export the complete payload to disk. Temporary files are automatically cleaned up when you replace the response or close the tab.

Background tabs inactive for more than **5 minutes** automatically release their parsed JSON/highlight buffers and re-parse lazily when you switch back.

---

## Vietnamese IME (Unikey / EVKey)

Rustman uses native GPUI text inputs compatible with Windows IME composition:
- Tested targets: URL bar, Params/Headers tables, JSON body editor, and Command Palette (`Ctrl+K`).
- If you notice doubled characters while typing Telex/VNI with Unikey/EVKey, verify the input method is set to **Unicode** and **Send keystroke by Clipboard** is off for native desktop windows.
