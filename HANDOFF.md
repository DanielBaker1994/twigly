# Twigly — Handoff Document

## Release rule (owner, 2026-11-30)

After every change that lands on `main`: commit, then **`make release`**. It pushes, builds and
signs the app on this Mac with the stable `kitchen-sink codesign` cert, and REPLACES the one
GitHub release (new tag `r<commits>-<sha>` published first, then every older release deleted),
so `releases/latest/download/<zip>` is always the newest build. Other Macs never clone or
build: `~/.dotfiles/setup.sh apps` installs from that release. `make
install` here builds the same zip and hands it to `setup.sh apps` — ONE install path for every
Mac; never add another install script. No versioned (`vX.Y.Z`) releases. Same rule in bansho,
twigly and murmur-youtube.

> **Note to the next agent:** The GUI was redesigned on 2026-11-29 around *tasks* (one card per ticket, one row per repo) with live preflight checks in the dialogs. See §3. Use the `TWIGLY_SCREENSHOT` harness (README → "Reviewing the UI without clicking") to see any UI change before claiming it works.

---

## 1. Goal & Agreed Architecture

**Twigly** is a lightweight macOS menu bar app + standalone headless Bash CLI for managing Git worktrees across multiple repositories (typically 3+ repos under `~/jira/WORKNAME-1234/<repo>`).

### Separation of Concerns
- **Standalone Bash CLI ([scripts/twigly-wt.sh](file:///Users/danielbaker/src/twigly/scripts/twigly-wt.sh)):** Completely independent of Rust and TOML. Takes explicit `--arg=val` (or `--arg val`) arguments including multi-repo `--roots=r1,r2,r3` and owns **all** preflight checks, Git worktree mutations (`create`, `rename`, `move`, `delete`), `.env`/file copying, named stashing, and optional `zoxide` registration.
- **Pure-Rust macOS Menu Bar GUI ([src/](file:///Users/danielbaker/src/twigly/src/)):** Built with `eframe` / `egui` + `tray-icon` + `objc2-app-kit`. Launches silently into the macOS menu bar (`LSUIElement = true`, no Dock icon), opens a chromeless floating panel (`Esc` / `Cmd+W` to hide), loads & hot-reloads an external `twigly.toml` via `notify`, displays/sorts worktrees by last commit time, and invokes `scripts/twigly-wt.sh` while streaming its live output to a bottom drawer.

---

## 2. File Map

| Path | Purpose |
| :--- | :--- |
| [Makefile](file:///Users/danielbaker/src/twigly/Makefile) | `make`, `make install` (build + zip → `setup.sh apps`), `make clean`, `make test`, `make help` |
| [Cargo.toml](file:///Users/danielbaker/src/twigly/Cargo.toml) | Rust dependencies (`eframe`/`egui` 0.31, `tray-icon` 0.20, `notify` 8, `rfd` 0.15, `objc2` 0.6 / `objc2-app-kit` 0.3, `serde`/`toml`, `chrono`, `image`) |
| [scripts/twigly-wt.sh](file:///Users/danielbaker/src/twigly/scripts/twigly-wt.sh) | Standalone Bash 3.2+ / 5+ CLI (`preflight`, `create`, `rename`, `move`, `delete`); supports `--arg=val` and `--arg val`; `zoxide` enabled by default and skipped gracefully if not installed |
| [scripts/bundle_macos.sh](file:///Users/danielbaker/src/twigly/scripts/bundle_macos.sh) | Builds release binary, assembles a fresh `target/bundle/Twigly.app` (icon, `Info.plist` with `LSUIElement = true`, `Resources/twigly-wt.sh`, photos), `xattr -cr`, signs with the stable identity (Developer ID › first keychain cert, i.e. the shared `kitchen-sink codesign` › ad-hoc) and verifies. Never touches /Applications |
| [tests/test_twigly_wt.sh](file:///Users/danielbaker/src/twigly/tests/test_twigly_wt.sh) | 22-assertion integration test suite for `twigly-wt.sh` across 3 temp repos (`repo1`, `repo2`, `repo3`) |
| [src/main.rs](file:///Users/danielbaker/src/twigly/src/main.rs) | Entrypoint; starts hidden in menu bar by default (`--show` opens window immediately) |
| [src/config.rs](file:///Users/danielbaker/src/twigly/src/config.rs) | TOML resolution (`$TWIGLY_CONFIG` → `~/.config/twigly/config_path` → `~/external/twigly.toml` → legacy `~/.config/twigly/config.toml`), starter template, `add_repo_to_config`, and the `notify` file watcher |
| [src/discovery.rs](file:///Users/danielbaker/src/twigly/src/discovery.rs) | Parallel read-only scanner (`git worktree list --porcelain`, `git log -1 --format=%ct%x00%s`, `git status --porcelain=v1`) + sort by last commit time |
| [src/bash_bridge.rs](file:///Users/danielbaker/src/twigly/src/bash_bridge.rs) | Locates `twigly-wt.sh`, translates TOML settings into `--arg=val` CLI arguments, spawns `bash`, and streams stdout/stderr lines to the GUI |
| [src/gui/](file:///Users/danielbaker/src/twigly/src/gui/) | `egui` UI. See the table in §3 |
| [src/gui/tray.rs](file:///Users/danielbaker/src/twigly/src/gui/tray.rs) | macOS menu bar icon (`assets/tray_icon.png` template image) + right-click menu (`Open Twigly`, `Reload Config`, `Open twigly.toml`, `Quit Twigly`) |
| [src/gui/macos.rs](file:///Users/danielbaker/src/twigly/src/gui/macos.rs) | AppKit `activateIgnoringOtherApps` / `hide`, `open -t` editor launch, and `pbcopy` clipboard helper |
| [assets/tray_icon.svg](file:///Users/danielbaker/src/twigly/assets/tray_icon.svg) | Vector source for the tiny-twigs-on-a-branch icon (`assets/tray_icon.png` 36x36 monochrome template, `assets/app_icon.png` 256x256 Spotlight icon) |
| [README.md](file:///Users/danielbaker/src/twigly/README.md) | `make` targets, CLI option reference, and external TOML docs |

---

## 3. Current State (updated 2026-11-29)

- **Commits on `main` (no git remote configured, so nothing pushed):** GUI redesign (`d2b1bd8`), start-hidden/focus/Spotlight-reopen + per-repo `copy_files` (`cedb91d`), plus docs.
- **Tests:** `cargo test` 9 passed; `./tests/test_twigly_wt.sh` 24 passed (also under macOS `/bin/bash` 3.2).
- **Config:** now `~/external/twigly.toml` (per-machine, outside Git). It was created from the starter template with no repos; add them via **Add repository…**. The earlier test config (which managed this repo itself, with `worktree_base = "/tmp"`) was renamed to `~/.config/twigly/config.toml.old`. `/private/tmp/FOLDER-1234/worktrees` (branch `FOLDER-1234`) still exists.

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

### 2026-12-20: Liquid Glass look (styling only, same look as Lens)
- **Window blur:** `macos::install_glass` (called from `update()` until it succeeds) inserts an `NSVisualEffectView`
  (`.hudWindow`, `.behindWindow`, active, dark) below winit's content view, layer-masked to radius 26, and sets the window
  non-opaque with a clear background. The GL surface does **not** hide it: no extra fix was needed (checked with the tint
  dropped to 0.25: the Finder windows behind show as a smooth blur, not sharp text).
- **Surface:** `theme::panel_fill` (violet-navy `#12102A` at 0.90) → daily photo (unchanged, 0.12) → `panel_edges` (border white 20 %,
  specular top edge). Radius 26 panel / 20 card / 16 row / 8 badge. Gradients and rings are vertex-coloured meshes (`theme.rs`).
- **Tokens:** every colour lives in `theme.rs` (no literals in `mod.rs` / `dialogs.rs`). White tints are premultiplied by hand
  (`white()`, `black()`, `wash()`): both `from_white_alpha` and `from_rgba_unmultiplied` go through linear space and come out much stronger.
  Accent is now cyan `#7FE0FF`, accent2 violet `#B18CFF`, warning gold `#FFC46B`, danger text `#FFA8A3` (red fill `#B2323A` behind white text).
- **Contrast test** (`theme::tests`): every text/background pair ≥ 4.5:1 over a pure white and a pure black backdrop. Decisions it forced:
  active pill gradient is white **30 % → 14 %** (Lens uses 42 % → 20 %, which gives white text only 3.3:1 over a white page);
  `INFO` is a lighter violet `#CBB4FF` (accent2 itself is 4.46:1 on a card); coloured pills sit on a black 40 % backing; faint text (white 62 %)
  is not used on selected / hover / badge surfaces (rows use dim, 74 %).
- **Verified:** `cargo test` (15), `tests/test_twigly_wt.sh` (39), clippy (no new warnings); real app over a white and a dark full-screen window
  (`~/glass-shots/glass-over-*.png`); harness scenes create / rename / delete / add / log / select / rename-selected / repos.
- **Not verified:** the `⋯` menus and combo-box popup (no harness scene; they use `Visuals.window_fill` = `POPUP_FILL`), the tray icon,
  Reduce Transparency, a Retina vs non-Retina display (shots were on the VM's 2x screen), the window shadow after resize.

## 4. Known Issues & Next Steps

1. **eframe quirk:** eframe always shows the window after the first frame. `mod.rs` re-hides it on frame 2, so there may be a one-frame flash at launch (not observed; the app isn't active at that point).
2. **Activation was checked only via `open`.** A real tray click and a real Spotlight launch weren't driven (no accessibility or screen-recording access here). The code path is the same one `open` exercised.
3. **Per-repo base/remote:** `twigly-wt.sh` takes one `--base` / `--remote` for every root. Multi-repo creates rely on `detect_default_branch` per repo, unless the user types a base in the dialog's Options. A per-root `--base-for` (like `--copy-file-for`) would fix repos with different default branches or remotes.
4. **Dark theme only.** There's no light-mode palette yet (all colours live in `theme.rs`).
5. **Tray icon** (`assets/tray_icon.png`) still hasn't been visually checked in a real menu bar, light or dark.
6. Script messages use the repo **folder** name (`basename(root)`) while the GUI uses the TOML `name`. They differ if you name a repo differently from its folder.
7. Clippy style lints remain: too-many-arguments on the arg builders, and large enum variants.
