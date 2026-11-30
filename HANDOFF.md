# Twigly — Handoff Document

## Release rule (owner, 2026-11-30)

After every change that lands on `main`: commit, then **`make release`**. It pushes, builds and
signs the app on this Mac with the stable `kitchen-sink codesign` cert, and REPLACES the one
GitHub release (new tag `r<commits>-<sha>` published first, then every older release deleted). Other Macs never build: they
install and update only from that release with `apps-update` (`~/.dotfiles/apps/apps-update.sh`:
sudo once, stop, swap /Applications, login items, permission panes). No versioned
(`vX.Y.Z`) releases. Same rule in bansho, twigly and murmur-youtube.

> **Note to the next agent:** The GUI was redesigned on 2026-11-29 around *tasks* (one card per ticket, one row per repo) with live preflight checks in the dialogs. See §3. Use the `TWIGLY_SCREENSHOT` harness (README → "Reviewing the UI without clicking") to see any UI change before claiming it works.

---

## 1. Goal & Agreed Architecture

**Twigly** is a lightweight macOS menu bar app + standalone headless Bash CLI for managing Git worktrees across multiple repositories (typically 3+ repos under `~/jira/WORKNAME-1234/<repo>`).

### Separation of Concerns
- **Standalone Bash CLI ([scripts/twigly-wt.sh](file:///Users/danielbaker/twigly/scripts/twigly-wt.sh)):** Completely independent of Rust and TOML. Takes explicit `--arg=val` (or `--arg val`) arguments including multi-repo `--roots=r1,r2,r3` and owns **all** preflight checks, Git worktree mutations (`create`, `rename`, `move`, `delete`), `.env`/file copying, named stashing, and optional `zoxide` registration.
- **Pure-Rust macOS Menu Bar GUI ([src/](file:///Users/danielbaker/twigly/src/)):** Built with `eframe` / `egui` + `tray-icon` + `objc2-app-kit`. Launches silently into the macOS menu bar (`LSUIElement = true`, no Dock icon), opens a chromeless floating panel (`Esc` / `Cmd+W` to hide), loads & hot-reloads an external `twigly.toml` via `notify`, displays/sorts worktrees by last commit time, and invokes `scripts/twigly-wt.sh` while streaming its live output to a bottom drawer.

---

## 2. File Map

| Path | Purpose |
| :--- | :--- |
| [Makefile](file:///Users/danielbaker/twigly/Makefile) | `make`, `make install` (password once, build, stop, swap /Applications, CLI link, launch), `make uninstall`, `make clean`, `make test`, `make help` |
| [Cargo.toml](file:///Users/danielbaker/twigly/Cargo.toml) | Rust dependencies (`eframe`/`egui` 0.31, `tray-icon` 0.20, `notify` 8, `rfd` 0.15, `objc2` 0.6 / `objc2-app-kit` 0.3, `serde`/`toml`, `chrono`, `image`) |
| [scripts/twigly-wt.sh](file:///Users/danielbaker/twigly/scripts/twigly-wt.sh) | Standalone Bash 3.2+ / 5+ CLI (`preflight`, `create`, `rename`, `move`, `delete`); supports `--arg=val` and `--arg val`; `zoxide` enabled by default and skipped gracefully if not installed |
| [scripts/bundle_macos.sh](file:///Users/danielbaker/twigly/scripts/bundle_macos.sh) | Builds release binary, assembles a fresh `target/bundle/Twigly.app` (icon, `Info.plist` with `LSUIElement = true`, `Resources/twigly-wt.sh`, photos), `xattr -cr`, signs with the stable identity (Developer ID › first keychain cert, i.e. the shared `kitchen-sink codesign` › ad-hoc) and verifies. Never touches /Applications |
| [scripts/install.sh](file:///Users/danielbaker/twigly/scripts/install.sh) | `install` / `uninstall` / `stop`: sudo up front, build first, stop every `twigly` process, `ditto` into /Applications, verify, lsregister, `~/.local/bin/twigly` link, launch |
| [tests/test_twigly_wt.sh](file:///Users/danielbaker/twigly/tests/test_twigly_wt.sh) | 22-assertion integration test suite for `twigly-wt.sh` across 3 temp repos (`repo1`, `repo2`, `repo3`) |
| [src/main.rs](file:///Users/danielbaker/twigly/src/main.rs) | Entrypoint; starts hidden in menu bar by default (`--show` opens window immediately) |
| [src/config.rs](file:///Users/danielbaker/twigly/src/config.rs) | TOML resolution (`$TWIGLY_CONFIG` → `~/.config/twigly/config_path` → `~/external/twigly.toml` → legacy `~/.config/twigly/config.toml`), starter template, `add_repo_to_config`, and the `notify` file watcher |
| [src/discovery.rs](file:///Users/danielbaker/twigly/src/discovery.rs) | Parallel read-only scanner (`git worktree list --porcelain`, `git log -1 --format=%ct%x00%s`, `git status --porcelain=v1`) + sort by last commit time |
| [src/bash_bridge.rs](file:///Users/danielbaker/twigly/src/bash_bridge.rs) | Locates `twigly-wt.sh`, translates TOML settings into `--arg=val` CLI arguments, spawns `bash`, and streams stdout/stderr lines to the GUI |
| [src/gui/](file:///Users/danielbaker/twigly/src/gui/) | `egui` UI. See the table in §3 |
| [src/gui/tray.rs](file:///Users/danielbaker/twigly/src/gui/tray.rs) | macOS menu bar icon (`assets/tray_icon.png` template image) + right-click menu (`Open Twigly`, `Reload Config`, `Open twigly.toml`, `Quit Twigly`) |
| [src/gui/macos.rs](file:///Users/danielbaker/twigly/src/gui/macos.rs) | AppKit `activateIgnoringOtherApps` / `hide`, `open -t` editor launch, and `pbcopy` clipboard helper |
| [assets/tray_icon.svg](file:///Users/danielbaker/twigly/assets/tray_icon.svg) | Vector source for the tiny-twigs-on-a-branch icon (`assets/tray_icon.png` 36x36 monochrome template, `assets/app_icon.png` 256x256 Spotlight icon) |
| [README.md](file:///Users/danielbaker/twigly/README.md) | `make` targets, CLI option reference, and external TOML docs |

---

## 3. Current State (updated 2026-11-29)

- **Commits on `main` (no git remote configured, so nothing pushed):** GUI redesign (`d2b1bd8`), start-hidden/focus/Spotlight-reopen + per-repo `copy_files` (`cedb91d`), plus docs.
- **Tests:** `cargo test` 9 passed; `./tests/test_twigly_wt.sh` 24 passed (also under macOS `/bin/bash` 3.2).
- **Config:** now `~/external/twigly.toml` (per-machine, outside Git). It was created from the starter template with no repos; add them via **Add repository…**. The earlier test config (which managed this repo itself, with `worktree_base = "/tmp"`) was renamed to `~/.config/twigly/config.toml.old`. `/private/tmp/FOLDER-1234/worktrees` (branch `FOLDER-1234`) still exists.
- **Installed app:** `/Applications/Twigly.app` is still the *old* build (it was running during this session). Run `make install` to replace it.

### GUI layout (src/gui/)

| File | Role |
| :--- | :--- |
| `mod.rs` | App state, background polling (scan, preflight job, action job), header / toolbar / task cards / repos section / status bar / log, and the `Intent` pattern: views push intents, applied after drawing |
| `dialogs.rs` | Create / Add-to-repo / Rename / Delete modals. `Checks` debounces (250 ms) and re-runs `twigly-wt.sh preflight …` whenever the args change, and the primary button only enables on exit 0 |
| `model.rs` | Groups worktrees into `TaskGroup`s by branch (or ticket folder when detached), plain-language status phrases, and parses/groups script output lines (`[ok] [repo] msg`) into checks, with path shortening |
| `theme.rs` | Palette, SF Pro / SF Mono loading (falls back to egui fonts), custom-painted icons, `Btn`, pills |
| `snapshot.rs` | `TWIGLY_SCREENSHOT` harness: renders a scene, saves a PNG, exits. `*-run` scenes inject Enter to run real operations |
| `macos.rs` | Activation (`activate` + make key window), Finder/Terminal/editor/clipboard helpers, Spotlight reopen hook |

### Verified this session (demo repos in a scratch dir, via the screenshot harness)
- Create (3 repos), Add-to-repo, Rename (sync: branch + folder), and Delete (dirty → named stash, folders removed, branch kept) all ran end to end through the real dialog code path.
- With the bundled `.app`: it starts hidden; a second `open` (Spotlight-style) fires the reopen handler, the app becomes active, and the panel becomes the key window.

### 2026-11-30
- **Repositories** section is pinned above the scrolling task list (still collapsible).
- **Multi-select rename:** tasks spanning 2+ repos show a checkbox on each row. Ticking some (not all) swaps the card's Rename for **Rename N selected** + **Clear**, which opens Rename with only the ticked worktrees' roots (the dialog says which repos stay on the old name). The selection is kept by worktree path and pruned after each scan.
- **Background photo:** `gui/photo.rs` paints a daily rotating Japan photo (`assets/photos`, same set and rule as Ghostty / Home Files: local-day index in filename order) at opacity 0.12, behind slightly see-through cards. It loads from `$TWIGLY_PHOTOS`, then `Twigly.app/Contents/Resources/photos` (copied by `bundle_macos.sh`), then `assets/photos`. Note: `Color32::from_white_alpha` converts via linear space (~3x stronger), so the tint is built premultiplied by hand.

## 4. Known Issues & Next Steps

1. **eframe quirk:** eframe always shows the window after the first frame. `mod.rs` re-hides it on frame 2, so there may be a one-frame flash at launch (not observed; the app isn't active at that point).
2. **Activation was checked only via `open`.** A real tray click and a real Spotlight launch weren't driven (no accessibility or screen-recording access here). The code path is the same one `open` exercised.
3. **Per-repo base/remote:** `twigly-wt.sh` takes one `--base` / `--remote` for every root. Multi-repo creates rely on `detect_default_branch` per repo, unless the user types a base in the dialog's Options. A per-root `--base-for` (like `--copy-file-for`) would fix repos with different default branches or remotes.
4. **Dark theme only.** There's no light-mode palette yet (all colours live in `theme.rs`).
5. **Tray icon** (`assets/tray_icon.png`) still hasn't been visually checked in a real menu bar, light or dark.
6. Script messages use the repo **folder** name (`basename(root)`) while the GUI uses the TOML `name`. They differ if you name a repo differently from its folder.
7. Clippy style lints remain: too-many-arguments on the arg builders, and large enum variants.
