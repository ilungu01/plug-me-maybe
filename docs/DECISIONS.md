# Decisions and deviations from PLAN.md

This log records where the implementation differs from PLAN.md or fills in a detail it left open.

## Phase 1: skeleton

- **Tauri 2.13 / tauri-build 2.8, Rust ≥ 1.92.** These are the latest stable 2.x releases. Tauri 3 is
  in alpha, and the plan targets v2. Their MSRV is 1.92, so `src-tauri/Cargo.toml` sets
  `rust-version = "1.92"`. `rust-toolchain.toml` uses `channel = "stable"`, as planned. An older
  local stable toolchain must be updated with `rustup update stable`.
- **Edition 2024, workspace resolver 3.**
- **The library is a plain `rlib`.** Tauri's template also builds `staticlib`/`cdylib`, but only
  mobile targets need those, and mobile is a non-goal. Dropping them speeds up builds.
- **Tray icon in phase 1** is the app's default window icon (the bundle icon embedded by
  `generate_context!`). The code-drawn battery glyph arrives in phase 3.
- **`show_menu_on_left_click(false)`** keeps left-click free for "open main window" (phase 4).
  In Tauri ≥ 2.2 this replaces the deprecated `menu_on_left_click`.
- **App icons** in `src-tauri/icons/` are placeholders: a white battery outline with a green fill on
  a dark rounded square. They were drawn with a small script, not `cargo tauri icon`, because the
  Tauri CLI isn't required to work on the project. To replace them, run
  `cargo install tauri-cli` and then `cargo tauri icon path/to/1024.png`.
- **CSP** is `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:`.
  Tauri adds its own IPC origins at build time. This gets checked once real windows exist (phase 4).
- **`src-tauri/gen/` is gitignored.** `tauri-build` regenerates the ACL schemas there on every build.

## Phase 2: core logic

- **The global pause lives in `Monitor`,** not next to it in `AppState` as §3 sketches. Pause is a
  global snooze, so keeping it beside the per-device snooze means one place, and one test suite,
  covers both. `AppState` will hold the monitor.
- **`Monitor::update` returns `Update { alerts, resolved }`.** `resolved` lists devices whose
  critical alert re-armed (battery > critical + 5). Phase 5 uses it to close those alert cards.
  The plan says "charges back above the threshold". Using the hysteresis margin instead stops a
  card from flickering when the level wobbles around the threshold.
- **Re-arm steps run in sequence in one update.** A device that charges from critical to full
  between two ticks drops Critical → Low → Ok at once, so it gets a fresh Low alert later.
- **Clocks:** `SystemClock` uses wall time (`SystemTime`), not `Instant`. On macOS `Instant` stops
  during system sleep, which would stretch snoozes. `ScaledClock` (demo) speeds up time relative
  to its start. Any `Fn() -> f64` closure is a `Clock`, which the tests use.
- **Device state is kept across short disconnects,** so reconnecting doesn't repeat alerts. It's
  dropped after 24 h without a report, so memory stays bounded.
- **"Not draining"** means a fitted slope ≥ −1e-6 %/s (about 0.004 % per hour).
- **Settings:**
  - Keys are camelCase, both in the file and over IPC, so `ui/` can use them as-is.
  - Ranges are low 2–95 %, critical 1–94 % and interval 30–900 s. `critical < low` is enforced
    by lowering critical.
  - Parsing goes through `serde_json::Value`, field by field. A wrong type resets only that field
    and out-of-range numbers are clamped. `Deserialize` uses the same path, so values from the
    frontend are validated the same way.
  - Saving writes a temp file and renames it into place.
  - The `macosSystemProfiler` toggle from §4 already exists. Remembering a notification-permission
    denial is left to phase 5.
- **No new crates:** `serde`/`serde_json` were already in the dependency tree through Tauri. The
  tests use a small temp-dir helper instead of `tempfile`.
