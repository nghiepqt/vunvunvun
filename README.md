# Vun (EF Assistant)

**Capture a thought, and find a first step small enough to start.**

Vun is a local-first Windows desktop cognitive-scaffolding assistant designed for neurodivergent adults (autistic, ADHD, or both). It lowers the friction of capturing thoughts, turning unstructured dumps into concrete steps, and resuming stalled work without increasing demand or pressure.

> **Disclaimer:** Vun is a personal cognitive-scaffolding tool. It is not a medical device and does not replace professional support.

## What Vun Is (and Is Not)

- **Zero-friction capture:** Open a native borderless input from anywhere (`Ctrl+Shift+Space` by default), dump text, voice, or an image with zero required fields, and return directly to your previous window.
- **User-in-control proposals:** The system proposes structured items and step breakdowns; nothing is committed to user data without explicit user acceptance (`UserAcceptedProof`).
- **Low-demand design:** Countdowns are off by default, duration estimates are displayed as ranges rather than single points, and missed tasks reduce scope instead of escalating urgency.
- **Not a productivity scoreboard or general chatbot:** No streaks, no completion scores, no peer comparisons, and no guilt copy.

## MVP Capabilities

1. **F1 Capture:** Global hotkey opens a native Win32 input accepting text, voice, or pasted/dropped images into the inbox without blocking on a model or the network.
2. **F2 Structuring:** Turns unstructured inbox dumps into reviewable candidates (tasks, notes, events, questions) for explicit accept, edit, or discard.
3. **F3 Decomposition:** Breaks tasks down along a 1–5 granularity slider (from 3–5 coarse steps at level 1 to 12–25 tiny physical first movements at level 5).
4. **F8 Time Estimation:** Pure-Rust quantile estimation showing predicted duration ranges (P50/P80/P90) with countdowns off by default.
5. **F11 Workspace:** Spatially stable blocks (**Now**, **Today**, **Inbox**, **Parked**) that stay where you put them.

## Architecture & Tech Stack

Vun uses **Rust (Edition 2024)** across the workspace with a **Split-Surface Hybrid UI** ([ADR-004](docs/adr/ADR-004-rust-and-split-surface-ui.md)):

- **Resident Native Win32 Shell (`ef-win32`, `windows = "0.58"`):**
  - System tray (`Shell_NotifyIconW`), single-instance mutex + wakeup, launch-at-login (`StartupTask` / `HKCU\...\Run`, off by default), global hotkeys (`RegisterHotKey`), and pre-created native overlays.
  - **F1 Capture Overlay:** `MSFTEDIT_CLASS` RichEdit with `WS_EX_TOOLWINDOW | WS_EX_TOPMOST`, native Vietnamese IME support (Unikey/EVKey/Windows Telex), UIA `ITextProvider`, and prior foreground restoration before hiding.
  - **F7 Nudge Overlay:** `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST` so it never steals focus, paired with a global focus-unlock shortcut (`Ctrl+Alt+Shift+N`) and UIA live-region announcement (`IAccPropServices`).
  - **Activity Monitor:** Dedicated `HWND_MESSAGE` + `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` thread, `WTSRegisterSessionNotification` lock suppression, saturating `GetLastInputInfo` idle timing, and a dedicated MTA `IUIAutomation` fallback thread with a hard 250 ms timeout. Window titles are never stored in `activity_sample`.
- **Ephemeral WebView2 Workspace (`ui/workspace` via `wry` + `tao`):**
  - Constructed lazily when opening Workspace or Settings and **explicitly destroyed on close to tray**, terminating `msedgewebview2.exe` processes so resident idle RAM drops back below 40 MB.
  - Full WCAG 2.1 AA theming (`ui/tokens/palette.json` + `build/contrast-pairs.json`), `aria-live="polite"`, keyboard navigation, 200% zoom support, and `prefers-reduced-motion`.
- **Encrypted Local-First Data Layer ([ADR-002](docs/adr/ADR-002-sync-conflict-resolution.md), [Spike W4](docs/spikes/SPIKE-W4-sqlite-vec-sqlcipher.md)):**
  - `rusqlite` with `bundled-sqlcipher-vendored-openssl` (keys stored in Windows Credential Manager via `CredReadW`/`CredWriteW`), FTS5 (`unicode61 remove_diacritics 0` for Vietnamese diacritics), and statically linked `sqlite-vec` (`v0.1.9`) mapped via `fragment.local_rowid`.
  - Append-only `op_log` with Hybrid Logical Clocks (HLC) and base-62 fractional positioning; `ef-oplog` encapsulates `SyncWriteConn` privately so synced tables can only be mutated via `OpLog::apply`.
- **AI Routing, Tier-0 ML & Sidecar ([ADR-003](docs/adr/ADR-003-prompt-caching-strategy.md)):**
  - `ef-ai::Router` controls tier dispatch; `reqwest::Client` is forbidden everywhere except `ef-ai-transport` and `ef-gateway` (`clippy.toml`).
  - Versioned prompts (`ef-prompts`) and `schemars` output schemas enforce that models never emit dates, times, durations, deadlines, or numeric priorities.
  - Local `llama-server` sidecar supervised inside a Win32 Job Object (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
- **Packaging:** MSIX (`runFullTrust`, `x64` & `ARM64`) via `build/Pack-Msix.ps1`, plus standalone `vun.exe` (`PerMonitorV2` DPI manifest embedded via `winresource`).

## Repository Layout

```text
Cargo.toml                  Workspace root (Edition 2024, resolver = "3")
clippy.toml                 Disallows reqwest::Client outside ef-ai-transport & ef-gateway
crates/
  ef-core/                  Domain models, UserProfile, HLC, base-62 position, UserAcceptedProof
  ef-protocol/              Shared wire DTOs (FeatureId, AiTier, StopReason, LlmUsageRecord)
  ef-oplog/                 OpLog::apply() + private SyncWriteConn + SQLite authorizer
  ef-storage/               SQLCipher DB, 0001_init.sql, FTS5/sqlite-vec & async repositories
  ef-prompts/               Versioned prompt assets, schemars schemas, golden tests
  ef-ai-transport/          HTTP client crate gated by RouterDispatchToken
  ef-ai/                    Tier router, output validator, response cache
  ef-ml/                    Pure-Rust GBDT quantile evaluator, LinUCB, embeddings
  ef-sidecar/               Local sidecar supervisor, health checks, backoff
  ef-win32/                 ONLY crate allowing unsafe: Win32 shell, overlays, hooks, UIA, Job Object
  ef-app/                   Composition root (binary: vun), tray & ephemeral WebView2 bridge
gateway/
  ef-gateway/               axum cloud proxy service sharing ef-protocol
ui/
  tokens/                   palette.json shared across Win32 overlays and WebView2
  workspace/                Ephemeral WebView2 frontend (HTML/CSS/JS)
i18n/                       Localization catalog (en.json, vi.json)
packaging/msix/             AppxManifest.xml and Store Assets/
build/                      Policy/contrast/vocabulary checks and MSIX packaging script
docs/                       ADRs (docs/adr/) and verification records (docs/spikes/)
```

## Non-Negotiable Guardrails & Budgets

- **Performance budgets:** `< 150 ms` cold F1 capture wake from tray; `< 150 MB` idle memory footprint with no model loaded (target ~15–25 MB resident); `< 10 ms` offline task ranking; `< 250 ms` retrieval p95.
- **Accessibility (EN 301 549 / WCAG 2.1 AA):** `>= 4.5:1` text contrast and `>= 3.0:1` UI component contrast verified in CI; full keyboard operability; NVDA & Narrator verification; `prefers-reduced-motion` and 200% zoom support.
- **Compile-time & CI isolation:**
  - `#![forbid(unsafe_code)]` on every crate except `ef-win32` (`#![deny(unsafe_op_in_unsafe_fn)]`).
  - `warnings = "deny"` and `unwrap_used = "warn"` across all workspace crates.
  - `python3 ./build/check_policy.py` enforces banned vocabulary, WCAG contrast ratios, Cargo DAG rules, `op_log` write isolation, and MSIX manifest validity.

## Building, Testing & Running

### Cross-platform checks (Linux & Windows)

```bash
python3 ./build/check_policy.py
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

> **Note for Linux dev hosts:** `rusqlite` builds SQLCipher with `bundled-sqlcipher-vendored-openssl`, while `wry`, `tao`, and `windows` are target-gated under `[target.'cfg(windows)'.dependencies]`. Local Linux checks run the full workspace without GTK/WebKitGTK, and full Windows builds/tests + `x64`/`arm64` MSIX packaging run in [`.github/workflows/ci.yml`](.github/workflows/ci.yml).

### Windows binary & MSIX packaging

```powershell
# Run standalone binary (starts minimized to tray unless --open-workspace is passed)
cargo run -p ef-app -- --open-workspace

# Built-in Spike W1 & W2 diagnostic modes (see docs/spikes/SPIKE-W1-W2-verification.md)
.\vun.exe --spike-w2-probe
.\vun.exe --spike-w1-soak --duration-secs 86400 --report-interval-secs 300

# Package MSIX (Windows 10/11 SDK with makeappx.exe required)
cargo build --release -p ef-app --target x86_64-pc-windows-msvc
./build/Pack-Msix.ps1 -Platform x64 -BinaryPath target/x86_64-pc-windows-msvc/release/vun.exe
```

## Roadmap & Phase Status

| Phase | Scope | Status |
| :--- | :--- | :--- |
| **Phase 00** | Cargo workspace, MSIX packaging, CI policy gates, Spike W4 (`SQLCipher` + static `sqlite-vec`) | Completed |
| **Phase 01** | SQLite/SQLCipher migrations, `ef-oplog` HLC convergence, async repositories | Completed |
| **Phase 02** | Native Win32 shell, tray, global hotkeys, F1/F7 overlays, ephemeral WebView2, Win32 activity monitor, Spike W1/W2 verification harness | Completed |
| **Phase 03** | F1 Capture end-to-end (text, local Vietnamese voice, image attachments, background queue, minimal Inbox view) | Next |
| **Phase 04** | Tier router, `ef-gateway` cloud proxy, versioned prompts, output validators, F2 Structuring | Planned |
| **Phase 05** | F3 Decomposition (granularity 1–5), F11 Workspace & Settings | Planned |
| **Phase 06** | F8 pure-Rust estimation, range time display, Alpha packaging & release | Planned |
