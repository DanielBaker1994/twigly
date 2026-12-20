# Twigly

Lightweight macOS menu bar GUI (Rust) + standalone defensive Bash CLI (`scripts/twigly-wt.sh`) for managing Git worktrees across multiple repositories (`~/jira/WORKNAME-1234/<repo>`).

## Build & Install (`make`)

After a pull, `make install` is all you need.

```bash
make            # build + sign target/bundle/Twigly.app (touches nothing installed)
make install    # build + zip, then install it with ~/.dotfiles/setup.sh apps, like every Mac
make clean      # wipe target/ (cargo + bundle) and workspace junk
make test       # Bash CLI integration tests + Rust unit tests
make help       # list all make targets
```

`scripts/bundle_macos.sh` builds a fresh bundle every time, strips xattrs and signs it with a
stable identity: a Developer ID cert, else the first valid codesigning cert in the keychain
(the same "kitchen-sink codesign" cert bansho and murmur use), else ad-hoc. A stable
signature keeps macOS permissions across rebuilds. Override with
`TWIGLY_SIGN_IDENTITY="Your Cert" make install`. `setup.sh apps` does the stop / swap /
`~/.local/bin/twigly` link / launch.

---

## Using the menu bar app

Twigly starts hidden in the menu bar. Click the twig icon (or open Twigly from Spotlight) to show the panel.

- **Tasks, not repos.** Each card is one *task*: a branch name such as `PAY-1234` checked out as a worktree in each repo, side by side under `<worktree_base>/PAY-1234/`. Each repo gets one row in the card, saying what's in it: `2 commits ahead`, `1 modified · 3 new files`, or `no changes yet`. A repo that's in your config but not in the task shows **Add to <repo>**.
- **New task (⌘N).** Type a name and pick repos. Twigly re-runs `twigly-wt.sh preflight` as you type and lists what will happen per repo. **Create** is only enabled once the checks pass.
- **Rename / Delete.** Each card has a **Rename** button (or double-click the task name), which renames the branch and folder in every repo. **Delete** is in the card's `⋯` menu; a row's `⋯` menu deletes from one repo only. The delete dialog asks whether to stash or discard uncommitted changes, and whether to delete the branch too. Both dialogs show live checks before you confirm.
- **Status bar and log.** The bottom bar shows the result of the last action. **Show log** (⌘L) lists the exact `git` commands that ran and their output.
- **Repositories.** The collapsible section at the bottom shows each repo's main checkout: its branch and whether it has changes.
- **Look.** The panel is Liquid Glass: a behind-window blur under a violet-navy tint, with a faint daily photo, translucent cards and a cyan accent (same look as Lens). All colours are tokens in `src/gui/theme.rs`; `cargo test` checks every text pair stays at 4.5:1 or better over a white and a black page behind the glass.
- The panel floats above other windows and stays open when you click elsewhere. It only closes with **Esc**, the **✕** button, **⌘W**, or the menu bar icon.
- Shortcuts: ⌘N new task · ⌘F search · ⌘R refresh · ⌘L log · Esc close dialog / clear search / hide · ⌘W hide · ⌘Q quit.

### Reviewing the UI without clicking (development)

```bash
# Scenes: main (default), create, create-dup, delete, rename, add, repos, log
TWIGLY_CONFIG=/path/to/test.toml TWIGLY_SCREENSHOT=/tmp/shot.png \
  TWIGLY_SCREENSHOT_SCENE=create cargo run -- --show
```

Twigly renders the window, saves one frame as a PNG and exits. Scenes ending in `-run` (for example `create-run`) also press Enter in the dialog, so the real create/rename/delete runs end to end. Use those against throwaway repos only. `TWIGLY_SCREENSHOT_TASK=<name>` picks which task the scene targets. Scenes include `create`, `rename`, `delete`, `add`, `repos`, `log`, `select` (ticks two rows) and `rename-selected` (ticks two rows and opens Rename for just those).

---

## Headless Bash CLI (`twigly` / `scripts/twigly-wt.sh`)

Completely independent of the GUI and TOML config—just pass explicit arguments.

### Subcommands

| Command | What it does |
| :--- | :--- |
| `twigly create` | Create worktree(s) across 1+ repos (fetches `origin/<base>` by default) |
| `twigly rename` | Rename branch and/or move worktree folder (`sync`, `branch-only`, `folder-only`) |
| `twigly move` | Move worktree folder(s) to an explicit new destination |
| `twigly delete` | Remove worktree(s), with optional named stash & local branch deletion |
| `twigly preflight <cmd>` | Dry-check all safety blockers before running `<cmd>` (`exit 0` = clear, `exit 2` = blocked) |

### Common Options

| Flag | Description |
| :--- | :--- |
| `--roots=<p1,p2,...>` | Target repo roots (comma-separated, or space-separated with `--roots p1 p2`) |
| `-r, --root=<path>` | Add a single repo root (repeatable) |
| `--no-zoxide` | Disable `zoxide` add/remove (enabled by default whenever `zoxide` is installed). Only the task folder (e.g. `~/jira/PAY-1234`) is registered, never the repo worktrees inside it |
| `--dry-run` | Print the exact `git` / `zoxide` commands without executing them |

### Operation Options

- **`create`**: `--name=<branch>` `--dest=<dir>` `[--base=<branch>]` `[--remote=origin]` `[--no-fetch]` `[--copy-file=.env]` `[--copy-file-for=<root>::.env]` `[--exact-dest]`. Without `--base`, each repo's base is detected (remote HEAD → `main` → `master`). `--base=main` or `--base=master` falls back to the other in repos that only have one
- **`rename`**: `--old-name=<old>` `--new-name=<new>` `[--dest-base=~/jira]` `[--mode=sync|branch-only|folder-only]` `[--from=<exact_path>]`
- **`move`**: `--name=<name>` (or `--from=<exact_path>`) `--new-dest=<dir>` `[--exact-dest]`
- **`delete`**: `--name=<name>` (or `--path=<exact_path>`) `[--stash="reason"]` `[--delete-branch]` `[--force]`

### Quick Examples

```bash
# 1. Create a worktree across 3 repos at once (~/jira/WORKNAME-1234/{repo1,repo2,repo3})
twigly create \
  --name=WORKNAME-1234 \
  --dest=~/jira/WORKNAME-1234 \
  --roots=~/src/repo1,~/src/repo2,~/src/repo3 \
  --copy-file=.env

# 2. Check preflight blockers before mutating anything
twigly preflight create \
  --name=WORKNAME-1234 \
  --dest=~/jira/WORKNAME-1234 \
  --roots=~/src/repo1,~/src/repo2,~/src/repo3

# 3. Rename both branch and folder together across multiple repos
twigly rename \
  --old-name=WORKNAME-1234 \
  --new-name=WORKNAME-5678 \
  --dest-base=~/jira \
  --roots=~/src/repo1,~/src/repo2 \
  --mode=sync

# 4. Delete worktree across repos, stashing dirty changes with a descriptive message
twigly delete \
  --name=WORKNAME-5678 \
  --roots=~/src/repo1,~/src/repo2,~/src/repo3 \
  --stash="wip before cleanup" \
  --delete-branch
```

---

## Paths (everything outside this repo)

| Path | What |
|---|---|
| `/Applications/Twigly.app` | the app; `Contents/Resources/setup.sh install\|check\|uninstall` are its machine steps |
| `~/.local/bin/twigly` | link to `Contents/Resources/twigly-wt.sh` (made by `setup.sh install`) |
| `~/external/twigly.toml` | your settings: repos, `worktree_base` (never overwritten) |
| `~/Library/Logs/twigly/twigly.log` | log: start, config loads, every action's command, output and exit code (1 MB, then `.log.1`) |
| `~/Library/Caches/twigly/scan_cache.toml` | worktree scan cache, safe to delete |
| `~/jira/<TASK>/<repo>` | the worktrees it makes (`worktree_base`) |

## Config (`~/external/twigly.toml`)

Twigly's config is per machine and lives **outside this repo**, in `~/external/twigly.toml`, next to `~/external/.bashrc`. The same build works on every computer, and you never commit machine paths. On a new machine, open Twigly and click **Add repository…** for each repo (or copy your `twigly.toml` over). The app appends a `[[repos]]` entry for each one.

`$TWIGLY_CONFIG` overrides the path (tests, dev); there is no other lookup.

Edits reload live in the app, no restart needed. Example:

```toml
worktree_base = "~/jira"        # tasks go to ~/jira/<TASK>/<repo>

[[repos]]
name = "api"
path = "~/src/api"
copy_files = [".env"]           # copied into this repo's new worktrees only
# default_branch = "main"     # unset = auto-detect; main/master fall back to each other
# remote = "origin"
```
