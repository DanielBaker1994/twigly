#!/usr/bin/env bash
# Integration test suite for scripts/twigly-wt.sh
set -Eeuo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
TWIGLY="${SCRIPT_DIR}/scripts/twigly-wt.sh"

TMP_ROOT="$(cd "$(mktemp -d)" && pwd -P)"
trap 'rm -rf "$TMP_ROOT"' EXIT

PASS=0
FAIL=0

assert_eq() {
  local expected="$1" actual="$2" msg="$3"
  if [[ "$expected" == "$actual" ]]; then
    printf '  [PASS] %s\n' "$msg"
    PASS=$((PASS + 1))
  else
    printf '  [FAIL] %s (expected=%q, actual=%q)\n' "$msg" "$expected" "$actual" >&2
    FAIL=$((FAIL + 1))
  fi
}

assert_exists() {
  local p="$1" msg="$2"
  if [[ -e "$p" ]]; then
    printf '  [PASS] %s\n' "$msg"
    PASS=$((PASS + 1))
  else
    printf '  [FAIL] %s (missing: %s)\n' "$msg" "$p" >&2
    FAIL=$((FAIL + 1))
  fi
}

assert_not_exists() {
  local p="$1" msg="$2"
  if [[ ! -e "$p" ]]; then
    printf '  [PASS] %s\n' "$msg"
    PASS=$((PASS + 1))
  else
    printf '  [FAIL] %s (still exists: %s)\n' "$msg" "$p" >&2
    FAIL=$((FAIL + 1))
  fi
}

setup_repo() {
  local name="$1"
  local bare="${TMP_ROOT}/remotes/${name}.git"
  local work="${TMP_ROOT}/repos/${name}"
  mkdir -p "$bare" "$work"
  git init --bare -b main "$bare" >/dev/null 2>&1
  git clone "$bare" "$work" >/dev/null 2>&1
  git -C "$work" config user.email "test@twigly.dev"
  git -C "$work" config user.name "Twigly Test"
  printf 'hello %s\n' "$name" > "${work}/README.md"
  git -C "$work" add README.md
  git -C "$work" commit -m "initial commit in ${name}" >/dev/null 2>&1
  git -C "$work" push -u origin main >/dev/null 2>&1
  printf 'SECRET=%s\n' "$name" > "${work}/.env"
}

printf 'Setting up 3 test repos (repo1, repo2, repo3)...\n'
setup_repo repo1
setup_repo repo2
setup_repo repo3

R1="${TMP_ROOT}/repos/repo1"
R2="${TMP_ROOT}/repos/repo2"
R3="${TMP_ROOT}/repos/repo3"
JIRA="${TMP_ROOT}/jira"

# Create a mock zoxide in a custom bin dir
MOCK_BIN="${TMP_ROOT}/mock_bin"
ZOXIDE_LOG="${TMP_ROOT}/zoxide.log"
mkdir -p "$MOCK_BIN"
cat > "${MOCK_BIN}/zoxide" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "${ZOXIDE_LOG}"
EOF
chmod +x "${MOCK_BIN}/zoxide"

# Dirty root repo1 to verify create NEVER touches root working tree
printf 'uncommitted root edit\n' >> "${R1}/README.md"

printf '\n--- Test 1: Preflight & Multi-Repo Create + .env copy + zoxide ---\n'
PATH="${MOCK_BIN}:${PATH}" "$TWIGLY" preflight create \
  --name WORK-1001 \
  --dest "${JIRA}/WORK-1001" \
  --roots "$R1" "$R2" "$R3" >/dev/null
assert_eq "0" "$?" "preflight create succeeds across 3 repos"

PATH="${MOCK_BIN}:${PATH}" "$TWIGLY" create \
  --name=WORK-1001 \
  --dest="${JIRA}/WORK-1001" \
  --roots="${R1},${R2},${R3}" \
  --copy-file=.env >/dev/null
assert_exists "${JIRA}/WORK-1001/repo1/.git" "repo1 worktree created"
assert_exists "${JIRA}/WORK-1001/repo2/.git" "repo2 worktree created"
assert_exists "${JIRA}/WORK-1001/repo3/.git" "repo3 worktree created"
assert_exists "${JIRA}/WORK-1001/repo1/.env" ".env copied to repo1 worktree"
assert_eq "SECRET=repo1" "$(cat "${JIRA}/WORK-1001/repo1/.env")" ".env contents match"
assert_eq "1" "$(grep -c "uncommitted root edit" "${R1}/README.md")" "dirty root repo1 untouched"
assert_eq "1" "$(grep -c "^add " "$ZOXIDE_LOG")" "zoxide add called once (task folder only)"
assert_eq "add ${JIRA}/WORK-1001" "$(grep "^add " "$ZOXIDE_LOG")" "zoxide registers the task folder, not repo subfolders"

printf '\n--- Test 1b: --copy-file-for copies only into the named repo ---\n'
"$TWIGLY" create \
  --name=WORK-1500 \
  --dest="${JIRA}/WORK-1500" \
  --roots="${R2},${R3}" \
  --no-zoxide \
  --copy-file-for="${R2}::.env" >/dev/null
assert_exists "${JIRA}/WORK-1500/repo2/.env" ".env copied into repo2 (targeted)"
assert_not_exists "${JIRA}/WORK-1500/repo3/.env" ".env not copied into repo3"
"$TWIGLY" delete --name=WORK-1500 --roots="${R2},${R3}" --force --delete-branch --no-zoxide >/dev/null

printf '\n--- Test 2: Preflight blocks duplicate create ---\n'
set +e
"$TWIGLY" preflight create \
  --name WORK-1001 \
  --dest "${JIRA}/WORK-1001" \
  --roots "$R1" "$R2" >/dev/null 2>&1
rc=$?
set -e
assert_eq "2" "$rc" "duplicate create blocked with exit code 2"

printf '\n--- Test 3: Sync Rename (branch + folder) across 3 repos ---\n'
PATH="${MOCK_BIN}:${PATH}" "$TWIGLY" rename \
  --old-name=WORK-1001 \
  --new-name=WORK-2002 \
  --dest-base="$JIRA" \
  --roots="${R1},${R2},${R3}" \
  --mode=sync >/dev/null
assert_not_exists "${JIRA}/WORK-1001" "old ticket parent dir cleaned up"
assert_exists "${JIRA}/WORK-2002/repo1/.git" "repo1 moved to WORK-2002"
assert_exists "${JIRA}/WORK-2002/repo3/.git" "repo3 moved to WORK-2002"
assert_eq "WORK-2002" "$(git -C "${JIRA}/WORK-2002/repo1" symbolic-ref --short HEAD)" "repo1 branch renamed to WORK-2002"
assert_eq "WORK-2002" "$(git -C "${JIRA}/WORK-2002/repo2" symbolic-ref --short HEAD)" "repo2 branch renamed to WORK-2002"
assert_eq "1" "$(grep -c "^add ${JIRA}/WORK-2002\$" "$ZOXIDE_LOG")" "zoxide registers renamed task folder"
assert_eq "1" "$(grep -c "^remove ${JIRA}/WORK-1001\$" "$ZOXIDE_LOG")" "zoxide forgets old task folder"
assert_eq "0" "$(grep -c "^add .*/WORK-2002/" "$ZOXIDE_LOG")" "no repo subfolders added to zoxide on rename"

printf '\n--- Test 4: Delete blocks on dirty worktree, then succeeds with --stash & --delete-branch ---\n'
printf 'wip change\n' > "${JIRA}/WORK-2002/repo2/wip.txt"
set +e
"$TWIGLY" delete --name WORK-2002 --roots "$R1" "$R2" "$R3" >/dev/null 2>&1
rc=$?
set -e
assert_eq "2" "$rc" "delete blocked on dirty repo2 with exit code 2"
assert_exists "${JIRA}/WORK-2002/repo1/.git" "repo1 untouched when repo2 blocked preflight"

PATH="${MOCK_BIN}:${PATH}" "$TWIGLY" delete \
  --name WORK-2002 \
  --roots "$R1" "$R2" "$R3" \
  --stash "saving wip before cleanup" \
  --delete-branch >/dev/null
assert_not_exists "${JIRA}/WORK-2002" "ticket dir removed after multi-repo delete"
assert_eq "1" "$(git -C "$R2" stash list | grep -c 'saving wip before cleanup')" "descriptive stash saved in repo2"
set +e
git -C "$R1" show-ref --verify --quiet refs/heads/WORK-2002
branch_rc=$?
set -e
assert_eq "1" "$branch_rc" "branch WORK-2002 deleted in repo1"

printf '\n--- Test 5: Graceful skip when zoxide is NOT installed ---\n'
# Build a PATH that has git + coreutils, but definitely no zoxide
NO_ZOXIDE_BIN="${TMP_ROOT}/no_zoxide_bin"
mkdir -p "$NO_ZOXIDE_BIN"
ln -s "$(command -v git)" "${NO_ZOXIDE_BIN}/git"
PATH="${NO_ZOXIDE_BIN}:/usr/bin:/bin" "$TWIGLY" create \
  --name WORK-3003 \
  --dest "${JIRA}/WORK-3003" \
  --roots "$R1" >/dev/null
assert_exists "${JIRA}/WORK-3003/repo1/.git" "create succeeds cleanly without zoxide on PATH"

printf '\n--- Test 6: Guard against deleting main repo checkout ---\n'
set +e
"$TWIGLY" delete --path "$R1" --roots "$R1" >/dev/null 2>&1
rc=$?
set -e
assert_eq "2" "$rc" "refuses to delete main repo checkout"

printf '\n--- Test 7: main vs master — base resolves either way ---\n'
MBARE="${TMP_ROOT}/remotes/legacy.git"
MWORK="${TMP_ROOT}/repos/legacy"
mkdir -p "$MBARE" "$MWORK"
git init --bare -b master "$MBARE" >/dev/null 2>&1
git clone "$MBARE" "$MWORK" >/dev/null 2>&1
git -C "$MWORK" config user.email "test@twigly.dev"
git -C "$MWORK" config user.name "Twigly Test"
git -C "$MWORK" checkout -b master >/dev/null 2>&1 || true
printf 'legacy\n' > "${MWORK}/README.md"
git -C "$MWORK" add README.md
git -C "$MWORK" commit -m "initial commit on master" >/dev/null 2>&1
git -C "$MWORK" push -u origin master >/dev/null 2>&1
# Remove origin/HEAD so detection can't rely on it (some clones/tools lack it).
git -C "$MWORK" remote set-head origin --delete >/dev/null 2>&1 || true

"$TWIGLY" create --name=WORK-7001 --dest="${JIRA}/WORK-7001" --roots="${MWORK},${R1}" --no-zoxide >/dev/null
assert_exists "${JIRA}/WORK-7001/legacy/.git" "master-only repo: create with auto-detected base"
assert_exists "${JIRA}/WORK-7001/repo1/.git" "main repo alongside master repo in one task"

"$TWIGLY" create --name=WORK-7002 --dest="${JIRA}/WORK-7002" --roots="${MWORK}" --base=main --no-zoxide >/dev/null
assert_exists "${JIRA}/WORK-7002/legacy/.git" "--base=main falls back to master when main doesn't exist"
assert_eq "$(git -C "$MWORK" rev-parse origin/master)" "$(git -C "${JIRA}/WORK-7002/legacy" rev-parse HEAD)" "worktree starts from origin/master"

printf '\n--- Test 8: Reset --hard against remote branch (with fetch + remotes/ prefix) and local branch ---\n'
# Create a worktree in repo2 for reset testing
"$TWIGLY" create --name=WORK-8001 --dest="${JIRA}/WORK-8001" --roots="${R2}" --no-zoxide >/dev/null
WT8="${JIRA}/WORK-8001/repo2"

# Push a brand-new remote branch `feature/1234` from a second clone so repo2 doesn't have it locally yet
R2_OTHER="${TMP_ROOT}/repos/repo2_other"
git clone "${TMP_ROOT}/remotes/repo2.git" "$R2_OTHER" >/dev/null 2>&1
git -C "$R2_OTHER" config user.email "test@twigly.dev"
git -C "$R2_OTHER" config user.name "Twigly Test"
git -C "$R2_OTHER" checkout -b feature/1234 >/dev/null 2>&1
printf 'from remote 1234\n' > "${R2_OTHER}/remote.txt"
git -C "$R2_OTHER" add remote.txt
git -C "$R2_OTHER" commit -m "remote feature 1234" >/dev/null 2>&1
git -C "$R2_OTHER" push -u origin feature/1234 >/dev/null 2>&1
REMOTE_SHA="$(git -C "$R2_OTHER" rev-parse HEAD)"

# Preflight allows remote ref even before fetch (warns), and strips `remotes/` prefix pasted from `git branch -a`
"$TWIGLY" preflight reset --path="$WT8" --roots="$R2" --target="  remotes/origin/feature/1234  " --no-zoxide >/dev/null
assert_eq "0" "$?" "preflight reset succeeds for unfetched remotes/origin/... branch"

# Actual reset fetches and hard-resets the worktree branch to match origin/feature/1234
"$TWIGLY" reset --path="$WT8" --roots="$R2" --target="remotes/origin/feature/1234" --no-zoxide >/dev/null
assert_eq "$REMOTE_SHA" "$(git -C "$WT8" rev-parse HEAD)" "reset --hard matches fetched remote branch commit"
assert_eq "WORK-8001" "$(git -C "$WT8" symbolic-ref --short HEAD)" "worktree stays on its own branch name"
assert_exists "${WT8}/remote.txt" "remote branch file present after reset --hard"

# Create a local branch with a distinct commit, dirty the worktree, and reset --hard with --stash
git -C "$R2" checkout -b local-target >/dev/null 2>&1
printf 'from local target\n' > "${R2}/local.txt"
git -C "$R2" add local.txt
git -C "$R2" commit -m "local target commit" >/dev/null 2>&1
LOCAL_SHA="$(git -C "$R2" rev-parse HEAD)"
git -C "$R2" checkout main >/dev/null 2>&1

printf 'dirty before reset\n' >> "${WT8}/README.md"
"$TWIGLY" reset --path="$WT8" --roots="$R2" --target="local-target" --stash="saved before reset" --no-zoxide >/dev/null
assert_eq "$LOCAL_SHA" "$(git -C "$WT8" rev-parse HEAD)" "reset --hard matches local branch commit"
assert_eq "1" "$(git -C "$R2" stash list | grep -c 'saved before reset')" "stash saved before reset when --stash passed"

# Preflight blocks on unknown branch and on main checkout
set +e
"$TWIGLY" preflight reset --path="$WT8" --roots="$R2" --target="does-not-exist" --no-zoxide >/dev/null 2>&1
rc_missing=$?
"$TWIGLY" preflight reset --path="$R2" --roots="$R2" --target="local-target" --no-zoxide >/dev/null 2>&1
rc_main=$?
set -e
assert_eq "2" "$rc_missing" "preflight reset blocks on unknown local branch"
assert_eq "2" "$rc_main" "preflight reset refuses main repo checkout"

printf '\nResults: %d passed, %d failed\n' "$PASS" "$FAIL"
[[ "$FAIL" -eq 0 ]]
