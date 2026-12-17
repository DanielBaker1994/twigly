#!/usr/bin/env bash
# twigly-wt.sh — Standalone defensive Bash CLI for multi-repo Git worktree operations.
#
# Can be invoked completely independently of the Twigly GUI (no TOML required),
# or invoked by Twigly.app with explicit arguments resolved from twigly.toml.
#
# Exit codes:
#   0  Success (or preflight clear)
#   1  Runtime or usage error
#   2  Preflight blocker(s) detected (no mutations performed)
#
# Compatible with macOS default Bash 3.2+ and Bash 5+.

set -Eeuo pipefail

readonly SCRIPT_NAME="twigly-wt.sh"
readonly VERSION="0.1.0"

# Global flags
DRY_RUN=0
USE_ZOXIDE=1
ZOXIDE_ADD_PARENT=0
NO_FETCH=0
FORCE=0
DELETE_BRANCH=0
EXACT_DEST=0
STASH_MSG=""
BASE_BRANCH=""
REMOTE_NAME="origin"
RENAME_MODE="sync"

# Global args
WT_NAME=""
OLD_NAME=""
NEW_NAME=""
TARGET_REF=""
DEST_DIR=""
DEST_BASE=""
EXACT_FROM=""
ROOTS=()
COPY_FILES=()
COPY_FOR=()   # entries: <normalized-root>::<relpath>

# Preflight counters
PREFLIGHT_BLOCKERS=0
PREFLIGHT_WARNINGS=0

# ---------------------------------------------------------------------------
# Logging helpers
# ---------------------------------------------------------------------------

log_info()  { printf '[info]  %s\n' "$*"; }
log_ok()    { printf '[ok]    %s\n' "$*"; }
log_warn()  { printf '[warn]  %s\n' "$*"; }
log_block() { printf '[block] %s\n' "$*" >&2; PREFLIGHT_BLOCKERS=$((PREFLIGHT_BLOCKERS + 1)); }
log_err()   { printf '[err]   %s\n' "$*" >&2; }

format_cmd() {
  local out=""
  local arg
  for arg in "$@"; do
    if [[ "$arg" =~ ^[A-Za-z0-9_./:@=-]+$ ]]; then
      out="${out} ${arg}"
    else
      local escaped="${arg//\'/\'\\\'\'}"
      out="${out} '${escaped}'"
    fi
  done
  printf '$%s\n' "$out"
}

run_cmd() {
  format_cmd "$@"
  if [[ "$DRY_RUN" -eq 1 ]]; then
    log_info "(dry-run) skipped execution"
    return 0
  fi
  "$@"
}

# ---------------------------------------------------------------------------
# Path & input helpers
# ---------------------------------------------------------------------------

expand_tilde() {
  local p="$1"
  case "$p" in
    "~")
      printf '%s\n' "$HOME"
      ;;
    "~/"*)
      printf '%s/%s\n' "$HOME" "${p#~/}"
      ;;
    *)
      printf '%s\n' "$p"
      ;;
  esac
}

normalize_path() {
  local p
  p="$(expand_tilde "$1")"
  # Strip trailing slashes (except root "/")
  while [[ "$p" != "/" && "$p" == */ ]]; do
    p="${p%/}"
  done
  if [[ -d "$p" ]]; then
    (cd "$p" && pwd -P)
  else
    local parent base
    parent="$(dirname "$p")"
    base="$(basename "$p")"
    if [[ -d "$parent" ]]; then
      printf '%s/%s\n' "$(cd "$parent" && pwd -P)" "$base"
    else
      printf '%s\n' "$p"
    fi
  fi
}

add_roots_arg() {
  local raw="$1"
  local IFS=','
  local part
  for part in $raw; do
    if [[ -n "$part" ]]; then
      ROOTS+=("$(normalize_path "$part")")
    fi
  done
}

# ---------------------------------------------------------------------------
# Git inspection helpers (read-only)
# ---------------------------------------------------------------------------

is_git_repo() {
  local dir="$1"
  [[ -d "$dir" ]] && git -C "$dir" rev-parse --is-inside-work-tree >/dev/null 2>&1
}

# True if <branch> exists as refs/remotes/<remote>/<branch> or refs/heads/<branch>.
branch_ref_exists() {
  local root="$1" remote="$2" branch="$3"
  git -C "$root" show-ref --verify --quiet "refs/remotes/${remote}/${branch}" \
    || git -C "$root" show-ref --verify --quiet "refs/heads/${branch}"
}

# Resolves the base branch for a repo. Works whether the repo uses `main` or
# `master` (a requested main/master that doesn't exist falls back to the other),
# so one config/--base value works across repos with different defaults.
# Order: --base if it exists → remote HEAD → main → master → current branch.
detect_default_branch() {
  local root="$1"
  local remote="$2"
  if [[ -n "$BASE_BRANCH" ]]; then
    if branch_ref_exists "$root" "$remote" "$BASE_BRANCH"; then
      printf '%s\n' "$BASE_BRANCH"
      return 0
    fi
    case "$BASE_BRANCH" in
      main|master) ;;  # fall through to auto-detection below
      *)
        printf '%s\n' "$BASE_BRANCH"
        return 0
        ;;
    esac
  fi
  local symref=""
  symref="$(git -C "$root" symbolic-ref --short "refs/remotes/${remote}/HEAD" 2>/dev/null || true)"
  if [[ -n "$symref" ]]; then
    printf '%s\n' "${symref#"${remote}/"}"
    return 0
  fi
  local candidate
  for candidate in main master; do
    if branch_ref_exists "$root" "$remote" "$candidate"; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  git -C "$root" symbolic-ref --short HEAD 2>/dev/null || printf 'main\n'
}

# Finds worktree info for a repo root matching a branch name, folder basename,
# parent ticket folder name, or exact path.
# Outputs: path|branch|locked|is_main  (or empty if not found)
find_worktree_in_repo() {
  local root="$1"
  local query="$2"
  local exact_path="${3:-}"
  local norm_root
  norm_root="$(normalize_path "$root")"

  local cur_path="" cur_branch="" cur_locked="0" is_first=1
  local found=""

  check_match() {
    local p="$1" b="$2" l="$3" m="$4"
    [[ -z "$p" ]] && return 0
    local norm_p
    norm_p="$(normalize_path "$p")"
    if [[ -n "$exact_path" ]]; then
      local norm_exact
      norm_exact="$(normalize_path "$exact_path")"
      if [[ "$norm_p" == "$norm_exact" ]]; then
        found="${norm_p}|${b}|${l}|${m}"
      fi
      return 0
    fi

    local p_base parent_base
    p_base="$(basename "$norm_p")"
    parent_base="$(basename "$(dirname "$norm_p")")"
    if [[ "$b" == "$query" || "$p_base" == "$query" || "$parent_base" == "$query" ]]; then
      # Prefer non-main worktree if both somehow match
      if [[ -z "$found" || "$m" == "0" ]]; then
        found="${norm_p}|${b}|${l}|${m}"
      fi
    fi
  }

  local line
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ -z "$line" ]]; then
      local is_main="0"
      if [[ "$is_first" -eq 1 || "$(normalize_path "$cur_path")" == "$norm_root" ]]; then
        is_main="1"
      fi
      check_match "$cur_path" "$cur_branch" "$cur_locked" "$is_main"
      cur_path=""
      cur_branch=""
      cur_locked="0"
      is_first=0
    else
      case "$line" in
        "worktree "*)
          cur_path="${line#worktree }"
          ;;
        "branch refs/heads/"*)
          cur_branch="${line#branch refs/heads/}"
          ;;
        "locked"*)
          cur_locked="1"
          ;;
      esac
    fi
  done < <(git -C "$root" worktree list --porcelain; printf '\n')

  printf '%s\n' "$found"
}

branch_checked_out_path() {
  local root="$1"
  local target_branch="$2"
  local cur_path="" cur_branch=""
  local line
  while IFS= read -r line || [[ -n "$line" ]]; do
    if [[ -z "$line" ]]; then
      if [[ "$cur_branch" == "$target_branch" && -n "$cur_path" ]]; then
        printf '%s\n' "$cur_path"
        return 0
      fi
      cur_path=""
      cur_branch=""
    else
      case "$line" in
        "worktree "*) cur_path="${line#worktree }" ;;
        "branch refs/heads/"*) cur_branch="${line#branch refs/heads/}" ;;
      esac
    fi
  done < <(git -C "$root" worktree list --porcelain; printf '\n')
  return 1
}

worktree_dirty_summary() {
  local wt_path="$1"
  local staged=0 unstaged=0 untracked=0
  local line
  while IFS= read -r line; do
    [[ -z "$line" ]] && continue
    local xy="${line:0:2}"
    if [[ "$xy" == "??" ]]; then
      untracked=$((untracked + 1))
    else
      local x="${xy:0:1}"
      local y="${xy:1:1}"
      [[ "$x" != " " ]] && staged=$((staged + 1))
      [[ "$y" != " " ]] && unstaged=$((unstaged + 1))
    fi
  done < <(git -C "$wt_path" status --porcelain=v1 2>/dev/null || true)
  printf '%d|%d|%d\n' "$staged" "$unstaged" "$untracked"
}

worktree_unpushed_count() {
  local wt_path="$1"
  git -C "$wt_path" rev-list --count '@{upstream}..HEAD' 2>/dev/null || printf '0\n'
}

# Normalizes a user-supplied branch/ref (e.g. from `git branch -a`):
# trims whitespace, strips leading `* ` / `+ `, and turns `remotes/<remote>/<branch>`
# into `<remote>/<branch>` unless a local branch literally has that name.
normalize_target_ref() {
  local root="$1"
  local ref="$2"
  ref="${ref#"${ref%%[![:space:]]*}"}"
  ref="${ref%"${ref##*[![:space:]]}"}"
  case "$ref" in
    "* "*|"+ "*)
      ref="${ref#? }"
      ref="${ref#"${ref%%[![:space:]]*}"}"
      ;;
  esac
  if [[ -z "$ref" ]]; then
    printf '\n'
    return 0
  fi
  if git -C "$root" show-ref --verify --quiet "refs/heads/${ref}" 2>/dev/null; then
    printf '%s\n' "$ref"
    return 0
  fi
  if [[ "$ref" == remotes/* ]]; then
    local stripped="${ref#remotes/}"
    if git -C "$root" show-ref --verify --quiet "refs/${ref}" 2>/dev/null \
       || split_remote_ref "$root" "$stripped" >/dev/null 2>&1; then
      ref="$stripped"
    fi
  fi
  printf '%s\n' "$ref"
}

# If <ref> starts with `<remote>/` for a configured remote in <root>,
# prints `<remote>|<branch>` and returns 0; otherwise returns 1.
split_remote_ref() {
  local root="$1"
  local ref="$2"
  local r
  while IFS= read -r r; do
    [[ -z "$r" ]] && continue
    if [[ "$ref" == "${r}/"* ]]; then
      local branch="${ref#"${r}/"}"
      if [[ -n "$branch" ]]; then
        printf '%s|%s\n' "$r" "$branch"
        return 0
      fi
    fi
  done < <(git -C "$root" remote 2>/dev/null || true)
  return 1
}

# ---------------------------------------------------------------------------
# Zoxide helpers (enabled by default, gracefully skipped if not installed)
# ---------------------------------------------------------------------------

zoxide_available() {
  [[ "$USE_ZOXIDE" -eq 1 ]] && command -v zoxide >/dev/null 2>&1
}

zoxide_add_path() {
  local target="$1"
  if [[ "$USE_ZOXIDE" -eq 0 ]]; then
    return 0
  fi
  if ! command -v zoxide >/dev/null 2>&1; then
    log_info "zoxide not found on PATH; skipping zoxide add"
    return 0
  fi
  run_cmd zoxide add "$target" || log_warn "zoxide add failed for ${target} (non-blocking)"
}

zoxide_remove_path() {
  local target="$1"
  if [[ "$USE_ZOXIDE" -eq 0 ]]; then
    return 0
  fi
  if ! command -v zoxide >/dev/null 2>&1; then
    log_info "zoxide not found on PATH; skipping zoxide remove"
    return 0
  fi
  run_cmd zoxide remove "$target" 2>/dev/null || true
}

# ---------------------------------------------------------------------------
# Helper to compute destination path for a repo
# ---------------------------------------------------------------------------

compute_target_path() {
  local root="$1"
  local dest="$2"
  local repo_name
  repo_name="$(basename "$root")"
  if [[ "$EXACT_DEST" -eq 1 && "${#ROOTS[@]}" -eq 1 ]]; then
    printf '%s\n' "$dest"
  else
    printf '%s/%s\n' "$dest" "$repo_name"
  fi
}

cleanup_empty_parent() {
  local child_path="$1"
  local parent_dir
  parent_dir="$(dirname "$child_path")"
  if [[ -d "$parent_dir" ]]; then
    if [[ -z "$(ls -A "$parent_dir" 2>/dev/null)" ]]; then
      run_cmd rmdir "$parent_dir" || true
    fi
  fi
}

# ---------------------------------------------------------------------------
# Preflight checks
# ---------------------------------------------------------------------------

preflight_create() {
  PREFLIGHT_BLOCKERS=0
  PREFLIGHT_WARNINGS=0

  if [[ -z "$WT_NAME" ]]; then
    log_block "Missing required --name for create"
    return 2
  fi
  if [[ -z "$DEST_DIR" ]]; then
    log_block "Missing required --dest for create"
    return 2
  fi
  if [[ "${#ROOTS[@]}" -eq 0 ]]; then
    log_block "At least one repo root (--roots / -r) is required"
    return 2
  fi

  local norm_dest
  norm_dest="$(normalize_path "$DEST_DIR")"
  local dest_parent
  dest_parent="$(dirname "$norm_dest")"
  if [[ -e "$dest_parent" && ! -w "$dest_parent" ]]; then
    log_block "Destination parent directory is not writable: ${dest_parent}"
  fi

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    if ! is_git_repo "$root"; then
      log_block "[${repo_name}] Not a valid Git repository: ${root}"
      continue
    fi

    if ! git -C "$root" check-ref-format --branch "$WT_NAME" >/dev/null 2>&1; then
      log_block "[${repo_name}] Invalid Git branch name: ${WT_NAME}"
      continue
    fi

    local target_path
    target_path="$(compute_target_path "$root" "$norm_dest")"
    if [[ -e "$target_path" ]]; then
      log_block "[${repo_name}] Target directory already exists: ${target_path}"
    fi

    local checked_out=""
    checked_out="$(branch_checked_out_path "$root" "$WT_NAME" || true)"
    if [[ -n "$checked_out" ]]; then
      log_block "[${repo_name}] Branch '${WT_NAME}' is already checked out at: ${checked_out}"
    fi

    local base
    base="$(detect_default_branch "$root" "$REMOTE_NAME")"
    if ! git -C "$root" show-ref --verify --quiet "refs/remotes/${REMOTE_NAME}/${base}" \
       && ! git -C "$root" show-ref --verify --quiet "refs/heads/${base}"; then
      log_warn "[${repo_name}] Base branch '${base}' not yet found locally (will attempt fetch from '${REMOTE_NAME}')"
      PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
    fi

    if [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]]; then
      log_ok "[${repo_name}] Ready -> ${target_path} (base: ${base})"
    fi
  done

  if [[ "$USE_ZOXIDE" -eq 1 ]] && ! command -v zoxide >/dev/null 2>&1; then
    log_info "zoxide is not installed; worktrees will be created without zoxide registration"
  fi

  [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]] && return 0 || return 2
}

preflight_rename() {
  PREFLIGHT_BLOCKERS=0
  PREFLIGHT_WARNINGS=0

  if [[ -z "$OLD_NAME" || -z "$NEW_NAME" ]]; then
    log_block "Both --old-name and --new-name are required for rename"
    return 2
  fi
  if [[ "$RENAME_MODE" != "sync" && "$RENAME_MODE" != "branch-only" && "$RENAME_MODE" != "folder-only" ]]; then
    log_block "Invalid --mode '${RENAME_MODE}' (expected sync, branch-only, or folder-only)"
    return 2
  fi
  if [[ "${#ROOTS[@]}" -eq 0 ]]; then
    log_block "At least one repo root (--roots / -r) is required"
    return 2
  fi

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    if ! is_git_repo "$root"; then
      log_block "[${repo_name}] Not a valid Git repository: ${root}"
      continue
    fi

    local info
    info="$(find_worktree_in_repo "$root" "$OLD_NAME" "$EXACT_FROM")"
    if [[ -z "$info" ]]; then
      log_block "[${repo_name}] Worktree '${OLD_NAME}' not found"
      continue
    fi

    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    if [[ "$RENAME_MODE" == "sync" || "$RENAME_MODE" == "branch-only" ]]; then
      if [[ -z "$wt_branch" ]]; then
        log_block "[${repo_name}] Worktree at ${wt_path} is in detached HEAD; cannot rename branch"
      else
        if ! git -C "$root" check-ref-format --branch "$NEW_NAME" >/dev/null 2>&1; then
          log_block "[${repo_name}] Invalid new branch name: ${NEW_NAME}"
        elif [[ "$wt_branch" != "$NEW_NAME" ]] && git -C "$root" show-ref --verify --quiet "refs/heads/${NEW_NAME}"; then
          log_block "[${repo_name}] Branch '${NEW_NAME}' already exists"
        fi
      fi
    fi

    if [[ "$RENAME_MODE" == "sync" || "$RENAME_MODE" == "folder-only" ]]; then
      if [[ "$wt_is_main" == "1" ]]; then
        log_block "[${repo_name}] Refusing to move the main repository checkout: ${wt_path}"
      fi
      if [[ "$wt_locked" == "1" ]]; then
        log_block "[${repo_name}] Worktree is locked: ${wt_path}"
      fi

      local new_path
      new_path="$(compute_rename_dest_path "$root" "$wt_path")"
      if [[ "$new_path" != "$wt_path" && -e "$new_path" ]]; then
        log_block "[${repo_name}] Destination path already exists: ${new_path}"
      fi

      local dirty
      dirty="$(worktree_dirty_summary "$wt_path")"
      local staged unstaged untracked
      IFS='|' read -r staged unstaged untracked <<< "$dirty"
      if (( staged + unstaged + untracked > 0 )); then
        log_warn "[${repo_name}] Worktree has local changes (staged:${staged}, modified:${unstaged}, untracked:${untracked}) — git worktree move preserves them"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      fi
    fi

    if [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]]; then
      log_ok "[${repo_name}] Ready to rename (${RENAME_MODE}): ${wt_path}"
    fi
  done

  [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]] && return 0 || return 2
}

compute_rename_dest_path() {
  local root="$1"
  local wt_path="$2"
  local repo_name
  repo_name="$(basename "$root")"

  if [[ -n "$DEST_BASE" ]]; then
    local norm_base
    norm_base="$(normalize_path "$DEST_BASE")"
    printf '%s/%s/%s\n' "$norm_base" "$NEW_NAME" "$repo_name"
  else
    local wt_base parent_dir parent_base grand_parent
    wt_base="$(basename "$wt_path")"
    parent_dir="$(dirname "$wt_path")"
    parent_base="$(basename "$parent_dir")"
    grand_parent="$(dirname "$parent_dir")"
    if [[ "$parent_base" == "$OLD_NAME" ]]; then
      printf '%s/%s/%s\n' "$grand_parent" "$NEW_NAME" "$wt_base"
    else
      printf '%s/%s\n' "$parent_dir" "$NEW_NAME"
    fi
  fi
}

preflight_move() {
  PREFLIGHT_BLOCKERS=0
  PREFLIGHT_WARNINGS=0

  if [[ -z "$WT_NAME" && -z "$EXACT_FROM" ]]; then
    log_block "Either --name or --from is required for move"
    return 2
  fi
  if [[ -z "$DEST_DIR" ]]; then
    log_block "Missing required --new-dest for move"
    return 2
  fi
  if [[ "${#ROOTS[@]}" -eq 0 ]]; then
    log_block "At least one repo root (--roots / -r) is required"
    return 2
  fi

  local norm_dest
  norm_dest="$(normalize_path "$DEST_DIR")"

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    if ! is_git_repo "$root"; then
      log_block "[${repo_name}] Not a valid Git repository: ${root}"
      continue
    fi

    local info
    info="$(find_worktree_in_repo "$root" "$WT_NAME" "$EXACT_FROM")"
    if [[ -z "$info" ]]; then
      log_block "[${repo_name}] Worktree '${WT_NAME:-$EXACT_FROM}' not found"
      continue
    fi

    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    if [[ "$wt_is_main" == "1" ]]; then
      log_block "[${repo_name}] Refusing to move the main repository checkout: ${wt_path}"
    fi
    if [[ "$wt_locked" == "1" ]]; then
      log_block "[${repo_name}] Worktree is locked: ${wt_path}"
    fi

    local target_path
    target_path="$(compute_target_path "$root" "$norm_dest")"
    if [[ -e "$target_path" ]]; then
      log_block "[${repo_name}] Destination already exists: ${target_path}"
    fi

    if [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]]; then
      log_ok "[${repo_name}] Ready to move: ${wt_path} -> ${target_path}"
    fi
  done

  [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]] && return 0 || return 2
}

preflight_delete() {
  PREFLIGHT_BLOCKERS=0
  PREFLIGHT_WARNINGS=0

  if [[ -z "$WT_NAME" && -z "$EXACT_FROM" ]]; then
    log_block "Either --name or --path is required for delete"
    return 2
  fi
  if [[ "${#ROOTS[@]}" -eq 0 ]]; then
    log_block "At least one repo root (--roots / -r) is required"
    return 2
  fi

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    if ! is_git_repo "$root"; then
      log_block "[${repo_name}] Not a valid Git repository: ${root}"
      continue
    fi

    local info
    info="$(find_worktree_in_repo "$root" "$WT_NAME" "$EXACT_FROM")"
    if [[ -z "$info" ]]; then
      log_block "[${repo_name}] Worktree '${WT_NAME:-$EXACT_FROM}' not found"
      continue
    fi

    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    if [[ "$wt_is_main" == "1" ]]; then
      log_block "[${repo_name}] Refusing to delete the main repository checkout: ${wt_path}"
      continue
    fi
    if [[ "$wt_locked" == "1" ]]; then
      log_block "[${repo_name}] Worktree is locked: ${wt_path} (unlock it first)"
      continue
    fi

    local dirty staged unstaged untracked
    dirty="$(worktree_dirty_summary "$wt_path")"
    IFS='|' read -r staged unstaged untracked <<< "$dirty"
    if (( staged + unstaged + untracked > 0 )); then
      if [[ -n "$STASH_MSG" ]]; then
        log_warn "[${repo_name}] Dirty worktree (staged:${staged}, modified:${unstaged}, untracked:${untracked}) — will stash as '${STASH_MSG}' before delete"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      elif [[ "$FORCE" -eq 1 ]]; then
        log_warn "[${repo_name}] Dirty worktree (staged:${staged}, modified:${unstaged}, untracked:${untracked}) — --force enabled"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      else
        log_block "[${repo_name}] Dirty worktree (staged:${staged}, modified:${unstaged}, untracked:${untracked}). Pass --stash <msg> or --force."
      fi
    fi

    if [[ "$DELETE_BRANCH" -eq 1 && -n "$wt_branch" ]]; then
      local unpushed
      unpushed="$(worktree_unpushed_count "$wt_path")"
      if [[ "$unpushed" -gt 0 ]]; then
        log_warn "[${repo_name}] Branch '${wt_branch}' has ${unpushed} unpushed commit(s)"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      fi
    fi

    if [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]]; then
      log_ok "[${repo_name}] Ready to delete: ${wt_path}"
    fi
  done

  [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]] && return 0 || return 2
}

preflight_reset() {
  PREFLIGHT_BLOCKERS=0
  PREFLIGHT_WARNINGS=0

  if [[ -z "$WT_NAME" && -z "$EXACT_FROM" ]]; then
    log_block "Either --name or --path is required for reset"
    return 2
  fi
  if [[ -z "$TARGET_REF" ]]; then
    log_block "Missing required --target for reset"
    return 2
  fi
  if [[ "${#ROOTS[@]}" -eq 0 ]]; then
    log_block "At least one repo root (--roots / -r) is required"
    return 2
  fi

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    if ! is_git_repo "$root"; then
      log_block "[${repo_name}] Not a valid Git repository: ${root}"
      continue
    fi

    local info
    info="$(find_worktree_in_repo "$root" "$WT_NAME" "$EXACT_FROM")"
    if [[ -z "$info" ]]; then
      log_block "[${repo_name}] Worktree '${WT_NAME:-$EXACT_FROM}' not found"
      continue
    fi

    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    if [[ "$wt_is_main" == "1" ]]; then
      log_block "[${repo_name}] Refusing to reset the main repository checkout: ${wt_path}"
      continue
    fi

    local norm_target
    norm_target="$(normalize_target_ref "$root" "$TARGET_REF")"
    if [[ -z "$norm_target" ]]; then
      log_block "[${repo_name}] Missing target branch or ref"
      continue
    fi

    local target_sha=""
    target_sha="$(git -C "$root" rev-parse --verify --quiet "${norm_target}^{commit}" 2>/dev/null || true)"
    local remote_split=""
    remote_split="$(split_remote_ref "$root" "$norm_target" || true)"

    if [[ -z "$target_sha" ]]; then
      if [[ "$NO_FETCH" -eq 0 && -n "$remote_split" ]]; then
        local r_name r_branch
        IFS='|' read -r r_name r_branch <<< "$remote_split"
        log_warn "[${repo_name}] Ref '${norm_target}' not found locally — will attempt fetch from '${r_name}'"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      else
        log_block "[${repo_name}] Target branch or ref not found: ${norm_target}"
        continue
      fi
    fi

    local dirty staged unstaged untracked
    dirty="$(worktree_dirty_summary "$wt_path")"
    IFS='|' read -r staged unstaged untracked <<< "$dirty"
    if (( staged + unstaged > 0 )); then
      if [[ -n "$STASH_MSG" ]]; then
        log_warn "[${repo_name}] Dirty worktree (staged:${staged}, modified:${unstaged}, untracked:${untracked}) — will stash as '${STASH_MSG}' before reset"
      else
        log_warn "[${repo_name}] Dirty worktree (staged:${staged}, modified:${unstaged}, untracked:${untracked}) — tracked changes will be discarded"
      fi
      PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
    elif (( untracked > 0 )); then
      if [[ -n "$STASH_MSG" ]]; then
        log_warn "[${repo_name}] Dirty worktree (staged:${staged}, modified:${unstaged}, untracked:${untracked}) — will stash as '${STASH_MSG}' before reset"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      else
        log_info "[${repo_name}] ${untracked} untracked file(s) will remain untouched by reset --hard"
      fi
    fi

    if [[ -n "$target_sha" ]]; then
      local lost
      lost="$(git -C "$wt_path" rev-list --count "${target_sha}..HEAD" 2>/dev/null || printf '0\n')"
      if [[ "$lost" -gt 0 ]]; then
        log_warn "[${repo_name}] ${lost} commit(s) on '${wt_branch:-HEAD}' are not in '${norm_target}' — reset --hard will move HEAD away from them"
        PREFLIGHT_WARNINGS=$((PREFLIGHT_WARNINGS + 1))
      fi
      local short_sha subject
      short_sha="$(git -C "$root" rev-parse --short "$target_sha" 2>/dev/null || printf '%s' "$target_sha")"
      subject="$(git -C "$root" log -1 --format=%s "$target_sha" 2>/dev/null || true)"
      if [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]]; then
        log_ok "[${repo_name}] Ready to reset '${wt_branch:-HEAD}' -> ${norm_target} (${short_sha}: ${subject})"
      fi
    elif [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]]; then
      log_ok "[${repo_name}] Ready to fetch & reset '${wt_branch:-HEAD}' -> ${norm_target}"
    fi
  done

  [[ "$PREFLIGHT_BLOCKERS" -eq 0 ]] && return 0 || return 2
}

# ---------------------------------------------------------------------------
# Mutating operations
# ---------------------------------------------------------------------------

do_create() {
  preflight_create || return $?

  local norm_dest
  norm_dest="$(normalize_path "$DEST_DIR")"
  if [[ ! -d "$norm_dest" ]]; then
    run_cmd mkdir -p "$norm_dest"
    # Re-resolve now that it exists (symlinked parents, e.g. /var → /private/var).
    norm_dest="$(normalize_path "$norm_dest")"
  fi

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    local base
    base="$(detect_default_branch "$root" "$REMOTE_NAME")"
    local target_path
    target_path="$(compute_target_path "$root" "$norm_dest")"

    log_info "=== [${repo_name}] Creating worktree ==="

    if [[ "$NO_FETCH" -eq 0 ]]; then
      if git -C "$root" remote get-url "$REMOTE_NAME" >/dev/null 2>&1; then
        run_cmd git -C "$root" fetch "$REMOTE_NAME" "$base"
      else
        log_info "[${repo_name}] No remote '${REMOTE_NAME}' configured; skipping fetch"
      fi
    fi

    local start_point=""
    if git -C "$root" show-ref --verify --quiet "refs/remotes/${REMOTE_NAME}/${base}"; then
      start_point="${REMOTE_NAME}/${base}"
    elif git -C "$root" show-ref --verify --quiet "refs/heads/${base}"; then
      start_point="${base}"
    else
      log_err "[${repo_name}] Cannot resolve base ref '${REMOTE_NAME}/${base}' or '${base}'"
      return 1
    fi

    if git -C "$root" show-ref --verify --quiet "refs/heads/${WT_NAME}"; then
      log_info "[${repo_name}] Local branch '${WT_NAME}' already exists; attaching worktree to it"
      run_cmd git -C "$root" worktree add "$target_path" "$WT_NAME"
    else
      run_cmd git -C "$root" worktree add -b "$WT_NAME" "$target_path" "$start_point"
    fi

    # Copy configured untracked files (e.g. .env) if present in root:
    # every --copy-file, plus --copy-file-for entries targeting this root.
    local rels=()
    if [[ "${#COPY_FILES[@]}" -gt 0 ]]; then
      rels=("${COPY_FILES[@]}")
    fi
    if [[ "${#COPY_FOR[@]}" -gt 0 ]]; then
      local entry
      for entry in "${COPY_FOR[@]}"; do
        if [[ "${entry%%::*}" == "$root" ]]; then
          rels+=("${entry#*::}")
        fi
      done
    fi
    if [[ "${#rels[@]}" -gt 0 ]]; then
      local rel
      for rel in "${rels[@]}"; do
        local src="${root}/${rel}"
        local dst="${target_path}/${rel}"
        if [[ -f "$src" ]]; then
          local dst_parent
          dst_parent="$(dirname "$dst")"
          [[ ! -d "$dst_parent" ]] && run_cmd mkdir -p "$dst_parent"
          run_cmd cp "$src" "$dst"
          log_ok "[${repo_name}] Copied ${rel}"
        fi
      done
    fi

    log_ok "[${repo_name}] Worktree created at ${target_path}"
  done

  # Register only the task folder (e.g. ~/jira/PAY-1234), not each repo inside it.
  zoxide_add_path "$norm_dest"
}

do_rename() {
  preflight_rename || return $?

  local old_folder="" new_folder=""
  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    local info
    info="$(find_worktree_in_repo "$root" "$OLD_NAME" "$EXACT_FROM")"
    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    log_info "=== [${repo_name}] Renaming (${RENAME_MODE}) ==="

    if [[ "$RENAME_MODE" == "sync" || "$RENAME_MODE" == "branch-only" ]]; then
      if [[ "$wt_branch" != "$NEW_NAME" ]]; then
        run_cmd git -C "$wt_path" branch -m "$wt_branch" "$NEW_NAME"
      else
        log_info "[${repo_name}] Branch already named '${NEW_NAME}'"
      fi
    fi

    if [[ "$RENAME_MODE" == "sync" || "$RENAME_MODE" == "folder-only" ]]; then
      local new_path
      new_path="$(compute_rename_dest_path "$root" "$wt_path")"
      if [[ "$new_path" != "$wt_path" ]]; then
        local new_parent
        new_parent="$(dirname "$new_path")"
        [[ ! -d "$new_parent" ]] && run_cmd mkdir -p "$new_parent"
        run_cmd git -C "$root" worktree move "$wt_path" "$new_path"
        cleanup_empty_parent "$wt_path"
        zoxide_remove_path "$wt_path"   # drop any per-repo entry from older versions
        old_folder="$(dirname "$wt_path")"
        new_folder="$(dirname "$new_path")"
        log_ok "[${repo_name}] Moved ${wt_path} -> ${new_path}"
      fi
    fi
  done

  # zoxide tracks the task folder only.
  if [[ -n "$new_folder" && "$old_folder" != "$new_folder" ]]; then
    [[ ! -d "$old_folder" ]] && zoxide_remove_path "$old_folder"
    zoxide_add_path "$new_folder"
  fi
}

do_move() {
  preflight_move || return $?

  local norm_dest
  norm_dest="$(normalize_path "$DEST_DIR")"

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    local info
    info="$(find_worktree_in_repo "$root" "$WT_NAME" "$EXACT_FROM")"
    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    local target_path
    target_path="$(compute_target_path "$root" "$norm_dest")"
    local target_parent
    target_parent="$(dirname "$target_path")"

    log_info "=== [${repo_name}] Moving worktree ==="
    [[ ! -d "$target_parent" ]] && run_cmd mkdir -p "$target_parent"
    run_cmd git -C "$root" worktree move "$wt_path" "$target_path"
    cleanup_empty_parent "$wt_path"
    zoxide_remove_path "$wt_path"
    [[ ! -d "$(dirname "$wt_path")" ]] && zoxide_remove_path "$(dirname "$wt_path")"
    log_ok "[${repo_name}] Moved ${wt_path} -> ${target_path}"
  done

  # zoxide tracks the task folder only.
  zoxide_add_path "$norm_dest"
}

do_delete() {
  preflight_delete || return $?

  local timestamp
  timestamp="$(date '+%Y-%m-%d %H:%M:%S')"

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    local info
    info="$(find_worktree_in_repo "$root" "$WT_NAME" "$EXACT_FROM")"
    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    log_info "=== [${repo_name}] Deleting worktree ==="

    local dirty staged unstaged untracked
    dirty="$(worktree_dirty_summary "$wt_path")"
    IFS='|' read -r staged unstaged untracked <<< "$dirty"

    if (( staged + unstaged + untracked > 0 )) && [[ -n "$STASH_MSG" ]]; then
      local full_msg="twigly: ${STASH_MSG} (${wt_branch:-detached} @ ${timestamp})"
      run_cmd git -C "$wt_path" stash push -u -m "$full_msg"
    fi

    if [[ "$FORCE" -eq 1 ]]; then
      run_cmd git -C "$root" worktree remove --force "$wt_path"
    else
      run_cmd git -C "$root" worktree remove "$wt_path"
    fi

    if [[ "$DELETE_BRANCH" -eq 1 && -n "$wt_branch" ]]; then
      if [[ "$FORCE" -eq 1 ]]; then
        run_cmd git -C "$root" branch -D "$wt_branch"
      else
        run_cmd git -C "$root" branch -d "$wt_branch" || log_warn "[${repo_name}] Branch '${wt_branch}' is not fully merged (use --force to delete)"
      fi
    fi

    zoxide_remove_path "$wt_path"
    cleanup_empty_parent "$wt_path"
    # Task folder gone (last repo removed) → forget it in zoxide too.
    [[ ! -d "$(dirname "$wt_path")" ]] && zoxide_remove_path "$(dirname "$wt_path")"
    log_ok "[${repo_name}] Deleted ${wt_path}"
  done
}

do_reset() {
  preflight_reset || return $?

  local timestamp
  timestamp="$(date '+%Y-%m-%d %H:%M:%S')"

  local root
  for root in "${ROOTS[@]}"; do
    local repo_name
    repo_name="$(basename "$root")"
    local info
    info="$(find_worktree_in_repo "$root" "$WT_NAME" "$EXACT_FROM")"
    local wt_path wt_branch wt_locked wt_is_main
    IFS='|' read -r wt_path wt_branch wt_locked wt_is_main <<< "$info"

    local norm_target
    norm_target="$(normalize_target_ref "$root" "$TARGET_REF")"

    log_info "=== [${repo_name}] Resetting worktree ==="

    if [[ "$NO_FETCH" -eq 0 ]]; then
      local remote_split=""
      remote_split="$(split_remote_ref "$root" "$norm_target" || true)"
      if [[ -n "$remote_split" ]]; then
        local r_name r_branch
        IFS='|' read -r r_name r_branch <<< "$remote_split"
        run_cmd git -C "$root" fetch "$r_name" "$r_branch"
      fi
    fi

    if [[ "$DRY_RUN" -eq 0 ]]; then
      if ! git -C "$root" rev-parse --verify --quiet "${norm_target}^{commit}" >/dev/null 2>&1; then
        log_err "[${repo_name}] Cannot resolve target ref '${norm_target}'"
        return 1
      fi
    fi

    if [[ -n "$STASH_MSG" ]]; then
      local dirty staged unstaged untracked
      dirty="$(worktree_dirty_summary "$wt_path")"
      IFS='|' read -r staged unstaged untracked <<< "$dirty"
      if (( staged + unstaged + untracked > 0 )); then
        local full_msg="twigly: ${STASH_MSG} (${wt_branch:-detached} @ ${timestamp})"
        run_cmd git -C "$wt_path" stash push -u -m "$full_msg"
      fi
    fi

    run_cmd git -C "$wt_path" reset --hard "$norm_target"

    local new_sha=""
    new_sha="$(git -C "$wt_path" rev-parse --short HEAD 2>/dev/null || true)"
    log_ok "[${repo_name}] Reset '${wt_branch:-HEAD}' to ${norm_target} (${new_sha})"
  done
}

# ---------------------------------------------------------------------------
# CLI Argument Parsing
# ---------------------------------------------------------------------------

usage() {
  cat <<EOF
${SCRIPT_NAME} v${VERSION} — Standalone multi-repo Git worktree CLI

Usage:
  ${SCRIPT_NAME} [preflight] <create|rename|move|delete|reset> [options]

Subcommands:
  create     Create worktree(s) across one or more repo roots (fetches origin/<base> by default)
  rename     Rename branch and/or worktree folder across one or more repo roots
  move       Move worktree folder(s) to a new destination
  delete     Remove worktree(s) with optional named stash and branch deletion
  reset      Hard-reset a worktree branch to match a local or remote branch
  preflight  Run safety checks only for any subcommand (exit 0=clear, 2=blocked)

Common Options:
  -r, --root=<path>            Add a repo root (repeatable)
      --roots=<p1,p2,...>      Add one or more repo roots (comma-separated, or space-separated with --roots p1 p2)
      --zoxide / --no-zoxide   Enable/disable zoxide registration (default: enabled if zoxide is installed)
      --dry-run                Print commands without executing them
  -h, --help                   Show this help

Create Options:
  --name=<branch>              Worktree & branch name (e.g. WORKNAME-1234)
  --dest=<dir>                 Destination directory (e.g. ~/jira/WORKNAME-1234)
  --base=<branch>              Base branch to branch off (default: auto-detect origin/HEAD or main)
  --remote=<name>              Remote name (default: origin)
  --no-fetch                   Skip git fetch before creating worktree
  --copy-file=<relpath>        Copy untracked file from repo root if present (repeatable, e.g. --copy-file=.env)
  --copy-file-for=<root>::<relpath>
                               Like --copy-file, but only for that one repo root (repeatable)
  --zoxide-add-parent          (no-op, kept for compatibility: the task folder is always the one registered)
  --exact-dest                 For single-repo creates, use --dest directly without appending repo name

Rename Options:
  --old-name=<name>            Existing branch or worktree folder name
  --new-name=<name>            New branch and/or folder name
  --dest-base=<dir>            Optional base directory for folder rename (e.g. ~/jira)
  --from=<path>                Match an exact worktree path (single-repo)
  --mode=<sync|branch-only|folder-only>  Default: sync

Move Options:
  --name=<name>                Existing branch or worktree folder name
  --from=<path>                Exact worktree path to move
  --new-dest=<dir>             New destination directory
  --exact-dest                 For single-repo moves, use --new-dest directly

Delete Options:
  --name=<name>                Existing branch or worktree folder name
  --path=<path>                Exact worktree path to delete
  --stash=<message>            Stash dirty changes with a descriptive name before deleting
  --delete-branch              Also delete the local git branch
  --force                      Force removal of dirty worktree / unmerged branch

Reset Options:
  --name=<name>                Existing branch or worktree folder name
  --path=<path>                Exact worktree path to reset
  --target=<ref>               Local or remote branch/ref to reset --hard to (e.g. origin/PAY-1234, remotes/origin/PAY-1234, main)
  --stash=<message>            Stash dirty changes with a descriptive name before resetting
  --no-fetch                   Skip git fetch when resetting to a remote branch
EOF
}

parse_args() {
  while [[ $# -gt 0 ]]; do
    local opt="$1"
    local val=""
    local has_eq=0
    if [[ "$opt" == --*=* ]]; then
      val="${opt#*=}"
      opt="${opt%%=*}"
      has_eq=1
    fi

    case "$opt" in
      -r|--root)
        if [[ "$has_eq" -eq 1 ]]; then
          add_roots_arg "$val"
          shift
        else
          [[ $# -lt 2 ]] && { log_err "$opt requires a value"; exit 1; }
          add_roots_arg "$2"
          shift 2
        fi
        ;;
      --roots)
        if [[ "$has_eq" -eq 1 ]]; then
          [[ -z "$val" ]] && { log_err "--roots requires at least one path"; exit 1; }
          add_roots_arg "$val"
          shift
        else
          shift
          if [[ $# -eq 0 || "$1" == -* ]]; then
            log_err "--roots requires at least one path"
            exit 1
          fi
          while [[ $# -gt 0 && "$1" != -* ]]; do
            add_roots_arg "$1"
            shift
          done
        fi
        ;;
      --name)
        if [[ "$has_eq" -eq 1 ]]; then WT_NAME="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--name requires a value"; exit 1; }
          WT_NAME="$2"; shift 2
        fi
        ;;
      --old-name)
        if [[ "$has_eq" -eq 1 ]]; then OLD_NAME="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--old-name requires a value"; exit 1; }
          OLD_NAME="$2"; shift 2
        fi
        ;;
      --new-name)
        if [[ "$has_eq" -eq 1 ]]; then NEW_NAME="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--new-name requires a value"; exit 1; }
          NEW_NAME="$2"; shift 2
        fi
        ;;
      --target)
        if [[ "$has_eq" -eq 1 ]]; then TARGET_REF="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--target requires a value"; exit 1; }
          TARGET_REF="$2"; shift 2
        fi
        ;;
      --dest|--new-dest)
        if [[ "$has_eq" -eq 1 ]]; then DEST_DIR="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "$opt requires a value"; exit 1; }
          DEST_DIR="$2"; shift 2
        fi
        ;;
      --dest-base)
        if [[ "$has_eq" -eq 1 ]]; then DEST_BASE="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--dest-base requires a value"; exit 1; }
          DEST_BASE="$2"; shift 2
        fi
        ;;
      --from|--path)
        if [[ "$has_eq" -eq 1 ]]; then EXACT_FROM="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "$opt requires a value"; exit 1; }
          EXACT_FROM="$2"; shift 2
        fi
        ;;
      --base)
        if [[ "$has_eq" -eq 1 ]]; then BASE_BRANCH="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--base requires a value"; exit 1; }
          BASE_BRANCH="$2"; shift 2
        fi
        ;;
      --remote)
        if [[ "$has_eq" -eq 1 ]]; then REMOTE_NAME="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--remote requires a value"; exit 1; }
          REMOTE_NAME="$2"; shift 2
        fi
        ;;
      --mode)
        if [[ "$has_eq" -eq 1 ]]; then RENAME_MODE="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--mode requires a value"; exit 1; }
          RENAME_MODE="$2"; shift 2
        fi
        ;;
      --copy-file)
        if [[ "$has_eq" -eq 1 ]]; then COPY_FILES+=("$val"); shift; else
          [[ $# -lt 2 ]] && { log_err "--copy-file requires a value"; exit 1; }
          COPY_FILES+=("$2"); shift 2
        fi
        ;;
      --copy-file-for)
        local spec
        if [[ "$has_eq" -eq 1 ]]; then spec="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--copy-file-for requires <root>::<relpath>"; exit 1; }
          spec="$2"; shift 2
        fi
        if [[ "$spec" != *"::"* ]]; then
          log_err "--copy-file-for expects <root>::<relpath>, got: ${spec}"
          exit 1
        fi
        COPY_FOR+=("$(normalize_path "${spec%%::*}")::${spec#*::}")
        ;;
      --stash)
        if [[ "$has_eq" -eq 1 ]]; then STASH_MSG="$val"; shift; else
          [[ $# -lt 2 ]] && { log_err "--stash requires a descriptive message"; exit 1; }
          STASH_MSG="$2"; shift 2
        fi
        ;;
      --no-fetch)
        NO_FETCH=1
        shift
        ;;
      --zoxide)
        USE_ZOXIDE=1
        shift
        ;;
      --no-zoxide)
        USE_ZOXIDE=0
        shift
        ;;
      --zoxide-add-parent)
        ZOXIDE_ADD_PARENT=1
        shift
        ;;
      --delete-branch)
        DELETE_BRANCH=1
        shift
        ;;
      --force)
        FORCE=1
        shift
        ;;
      --exact-dest)
        EXACT_DEST=1
        shift
        ;;
      --dry-run)
        DRY_RUN=1
        shift
        ;;
      -h|--help)
        usage
        exit 0
        ;;
      *)
        log_err "Unknown argument: $1"
        usage >&2
        exit 1
        ;;
    esac
  done
}

main() {
  if [[ $# -eq 0 ]]; then
    usage
    exit 1
  fi

  local preflight_only=0
  local cmd="$1"
  shift

  if [[ "$cmd" == "-h" || "$cmd" == "--help" ]]; then
    usage
    exit 0
  fi

  if [[ "$cmd" == "--version" ]]; then
    printf '%s %s\n' "$SCRIPT_NAME" "$VERSION"
    exit 0
  fi

  if [[ "$cmd" == "preflight" ]]; then
    preflight_only=1
    if [[ $# -eq 0 ]]; then
      log_err "preflight requires a subcommand (create|rename|move|delete|reset)"
      exit 1
    fi
    cmd="$1"
    shift
  fi

  parse_args "$@"

  case "$cmd" in
    create)
      if [[ "$preflight_only" -eq 1 ]]; then preflight_create; else do_create; fi
      ;;
    rename)
      if [[ "$preflight_only" -eq 1 ]]; then preflight_rename; else do_rename; fi
      ;;
    move)
      if [[ "$preflight_only" -eq 1 ]]; then preflight_move; else do_move; fi
      ;;
    delete)
      if [[ "$preflight_only" -eq 1 ]]; then preflight_delete; else do_delete; fi
      ;;
    reset)
      if [[ "$preflight_only" -eq 1 ]]; then preflight_reset; else do_reset; fi
      ;;
    *)
      log_err "Unknown subcommand: ${cmd}"
      usage >&2
      exit 1
      ;;
  esac
}

main "$@"
