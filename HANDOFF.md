# Twigly — Handoff Document

> **Note to the next agent (Opus) reviewing this repo:** Treat all changes here with a grain of salt and verify everything directly. The initial implementation had a glaring `egui` hit-testing bug (a header drag rect overlaid on top of the header buttons, breaking clicks on first launch), the GUI styling is utilitarian/unpolished and needs a real visual/UX pass, and the earlier CLI test left `/tmp/FOLDER-1234/worktrees` checked out on branch `FOLDER-1234` (which immediately tripped the duplicate-create preflight when the user tested `FOLDER-1234` in the GUI). Audit both the Rust GUI and the Bash script critically.

---

## 1. Goal & Agreed Architecture

**Twigly** is a lightweight macOS menu bar app + standalone headless Bash CLI for managing Git worktrees across multiple repositories (typically 3+ repos under `~/jira/WORKNAME-1234/<repo>`).

### Separation of Concerns
- **Standalone Bash CLI ([scripts/twigly-wt.sh](file:///Users/danielbaker/worktrees/scripts/twigly-wt.sh)):** Completely independent of Rust and TOML. Takes explicit `--arg=val` (or `--arg val`) arguments including multi-repo `--roots=r1,r2,r3` and owns **all** preflight checks, Git worktree mutations (`create`, `rename`, `move`, `delete`), `.env`/file copying, named stashing, and optional `zoxide` registration.
- **Pure-Rust macOS Menu Bar GUI ([src/](file:///Users/danielbaker/worktrees/src/)):** Built with `eframe` / `egui` + `tray-icon` + `objc2-app-kit`. Launches silently into the macOS menu bar (`LSUIElement = true`, no Dock icon), opens a chromeless floating panel (`Esc` / `Cmd+W` to hide), loads & hot-reloads an external `twigly.toml` via `notify`, displays/sorts worktrees by last commit time, and invokes `scripts/twigly-wt.sh` while streaming its live output to a bottom drawer.

---

## 2. File Map

| Path | Purpose |
| :--- | :--- |
| [Makefile](file:///Users/danielbaker/worktrees/Makefile) | Standard targets: `make`, `make build`, `make bundle`, `make test`, `make install`, `make uninstall`, `make clean`, `make help` |
| [Cargo.toml](file:///Users/danielbaker/worktrees/Cargo.toml) | Rust dependencies (`eframe`/`egui` 0.31, `tray-icon` 0.20, `notify` 8, `rfd` 0.15, `objc2` 0.6 / `objc2-app-kit` 0.3, `serde`/`toml`, `chrono`, `image`) |
| [scripts/twigly-wt.sh](file:///Users/danielbaker/worktrees/scripts/twigly-wt.sh) | Standalone Bash 3.2+ / 5+ CLI (`preflight`, `create`, `rename`, `move`, `delete`); supports `--arg=val` and `--arg val`; `zoxide` enabled by default and skipped gracefully if not installed |
| [scripts/bundle_macos.sh](file:///Users/danielbaker/worktrees/scripts/bundle_macos.sh) | Builds release binary, generates `AppIcon.icns`, writes `Info.plist` (`LSUIElement = true`), bundles `Resources/twigly-wt.sh`, code-signs `target/bundle/Twigly.app` (local cert `"Twigly Local Dev"` or ad-hoc `-`), and with `--install` copies to `/Applications/Twigly.app` + symlinks `~/.local/bin/twigly` |
| [tests/test_twigly_wt.sh](file:///Users/danielbaker/worktrees/tests/test_twigly_wt.sh) | 22-assertion integration test suite for `twigly-wt.sh` across 3 temp repos (`repo1`, `repo2`, `repo3`) |
| [src/main.rs](file:///Users/danielbaker/worktrees/src/main.rs) | Entrypoint; starts hidden in menu bar by default (`--show` opens window immediately) |
| [src/config.rs](file:///Users/danielbaker/worktrees/src/config.rs) | External TOML resolution (`$TWIGLY_CONFIG` → `~/.config/twigly/config_path` → `~/.config/twigly/config.toml`), starter TOML with commented examples, and `notify` live file watcher |
| [src/discovery.rs](file:///Users/danielbaker/worktrees/src/discovery.rs) | Parallel read-only scanner (`git worktree list --porcelain`, `git log -1 --format=%ct%x00%s`, `git status --porcelain=v1`) + sort by last commit time |
| [src/bash_bridge.rs](file:///Users/danielbaker/worktrees/src/bash_bridge.rs) | Locates `twigly-wt.sh`, translates TOML settings into `--arg=val` CLI arguments, spawns `bash`, and streams stdout/stderr lines to the GUI |
| [src/gui/mod.rs](file:///Users/danielbaker/worktrees/src/gui/mod.rs) | Main `egui` UI: chromeless panel, header bar, config alert banner, filter/sort bar, grouped worktree list, Create/Rename/Delete modals with preflight box, bottom Bash output drawer |
| [src/gui/tray.rs](file:///Users/danielbaker/worktrees/src/gui/tray.rs) | macOS menu bar icon (`assets/tray_icon.png` template image) + right-click menu (`Open Twigly`, `Reload Config`, `Open twigly.toml`, `Quit Twigly`) |
| [src/gui/macos.rs](file:///Users/danielbaker/worktrees/src/gui/macos.rs) | AppKit `activateIgnoringOtherApps` / `hide`, `open -t` editor launch, and `pbcopy` clipboard helper |
| [assets/tray_icon.svg](file:///Users/danielbaker/worktrees/assets/tray_icon.svg) | Vector source for the tiny-twigs-on-a-branch icon (`assets/tray_icon.png` 36x36 monochrome template, `assets/app_icon.png` 256x256 Spotlight icon) |
| [README.md](file:///Users/danielbaker/worktrees/README.md) | `make` targets, CLI option reference, and external TOML docs |

---

## 3. Current Local Test State

- **Git repo:** `/Users/danielbaker/worktrees` was initialized on `main` (`git log -1`: `95406c9 Initial Twigly commit`). Note that subsequent edits (`Makefile`, `--arg=val`, GUI drag fix, `HANDOFF.md`) are currently **uncommitted** in the working tree.
- **Existing test worktree:** `/private/tmp/FOLDER-1234/worktrees` (branch `FOLDER-1234`) currently exists from the CLI test, which is why creating `FOLDER-1234` again triggers the duplicate preflight blocker (`exit code 2`).
- **Default test config written:** `~/.config/twigly/config.toml` was created pointing to `/Users/danielbaker/worktrees` with `worktree_base = "/tmp"`.
- **Automated test status:**
  - `./tests/test_twigly_wt.sh`: 22 passed, 0 failed.
  - `cargo test`: 4 passed, 0 failed.
  - `make`: builds `target/bundle/Twigly.app` (1 minor dead-code warning on `RepoSnapshot::valid` in `src/discovery.rs`).

---

## 4. Known Issues & Areas That Need Work

1. **GUI Visual Polish & UX (High Priority):**
   - The current `egui` UI in `src/gui/mod.rs` looks crude/generic—default `egui` widgets, cramped spacing, basic borders, rough modal layout, and unrefined typography/hierarchy. Needs a proper visual redesign (or evaluation of whether `egui` styling/custom widgets vs. another native/webview approach gives the Ghostty/Raycast-level polish the user expects).
2. **macOS Spotlight Reopen & Window Behavior:**
   - Currently `activate_app()` is wired to tray clicks, but macOS `applicationShouldHandleReopen:hasVisibleWindows:` (clicking the app in Spotlight/Applications while it's already running hidden in the menu bar) is **not** explicitly hooked into the `NSApplicationDelegate` yet—verify how `winit`/`eframe` behaves when re-launched from Spotlight.
3. **Window Dragging & Focus:**
   - The header drag-overlay bug was patched by moving `Sense::drag()` onto the title labels and the empty spacer, but verify full window dragging, resizing, and keyboard focus (`Esc` when a `TextEdit` is focused vs. unfocused, `Cmd+W` behavior).
4. **Menu Bar Icon & Visual Check:**
   - `assets/tray_icon.png` and `assets/app_icon.png` were generated via a quick Python SDF script and have **not** been visually inspected on an actual macOS menu bar in Light/Dark mode.
5. **Multi-Repo Per-Repo Branch/Remote Overrides in GUI:**
   - In `src/bash_bridge.rs`, `build_create_args` only passes `--base` / `--remote` automatically when `repos.len() == 1` (for multi-repo creates, it relies on `twigly-wt.sh`'s `detect_default_branch` unless the user types a base override). If different repos in `twigly.toml` have different `default_branch` / `remote` values, verify whether that matches expectations.
6. **Clean up minor compiler warning & uncommitted changes:**
   - `RepoSnapshot::valid` in `src/discovery.rs` emits a `dead_code` warning in release builds.
   - Review `git status` and commit or clean up `/tmp/FOLDER-1234/worktrees` as desired.
