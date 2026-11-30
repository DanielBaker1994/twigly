# Twigly

Lightweight macOS menu bar GUI (Rust) + standalone defensive Bash CLI (`scripts/twigly-wt.sh`) for managing Git worktrees across multiple repositories (`~/jira/WORKNAME-1234/<repo>`).

## Build & Install (`make`)

```bash
make            # Build release binary + assemble & sign target/bundle/Twigly.app
make install    # Install /Applications/Twigly.app and symlink ~/.local/bin/twigly
make test       # Run Bash CLI integration tests + Rust unit tests
make clean      # Clean build artifacts (target/)
make uninstall  # Remove /Applications/Twigly.app and ~/.local/bin/twigly
make help       # List all make targets
```

To sign with a specific Keychain certificate (default: `Twigly Local Dev`):
```bash
make install SIGN_IDENTITY="Your Cert Name"
```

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
| `--no-zoxide` | Disable `zoxide` add/remove (enabled by default whenever `zoxide` is installed) |
| `--dry-run` | Print the exact `git` / `zoxide` commands without executing them |

### Operation Options

- **`create`**: `--name=<branch>` `--dest=<dir>` `[--base=main]` `[--remote=origin]` `[--no-fetch]` `[--copy-file=.env]` `[--zoxide-add-parent]` `[--exact-dest]`
- **`rename`**: `--old-name=<old>` `--new-name=<new>` `[--dest-base=~/jira]` `[--mode=sync|branch-only|folder-only]` `[--from=<exact_path>]`
- **`move`**: `--name=<name>` (or `--from=<exact_path>`) `--new-dest=<dir>` `[--exact-dest]`
- **`delete`**: `--name=<name>` (or `--path=<exact_path>`) `[--stash="reason"]` `[--delete-branch]` `[--force]`

### Quick Examples

```bash
# 1. Create a worktree across 3 repos at once (~/jira/WORKNAME-1234/{repo1,repo2,repo3})
twigly create \
  --name=WORKNAME-1234 \
  --dest=~/jira/WORKNAME-1234 \
  --roots=~/code/repo1,~/code/repo2,~/code/repo3 \
  --copy-file=.env

# 2. Check preflight blockers before mutating anything
twigly preflight create \
  --name=WORKNAME-1234 \
  --dest=~/jira/WORKNAME-1234 \
  --roots=~/code/repo1,~/code/repo2,~/code/repo3

# 3. Rename both branch and folder together across multiple repos
twigly rename \
  --old-name=WORKNAME-1234 \
  --new-name=WORKNAME-5678 \
  --dest-base=~/jira \
  --roots=~/code/repo1,~/code/repo2 \
  --mode=sync

# 4. Delete worktree across repos, stashing dirty changes with a descriptive message
twigly delete \
  --name=WORKNAME-5678 \
  --roots=~/code/repo1,~/code/repo2,~/code/repo3 \
  --stash="wip before cleanup" \
  --delete-branch
```

---

## External TOML Config (GUI)

Twigly resolves its TOML config in order:
1. `TWIGLY_CONFIG` environment variable
2. `~/.config/twigly/config_path` (pointer file storing an external path, set via **Link External TOML...** in the GUI)
3. `~/.config/twigly/config.toml`

If no TOML exists on first launch, Twigly alerts you and can generate a starter `twigly.toml` filled with commented-out examples. External edits reload live in the GUI without restarting.
