#!/bin/sh
# Deploy against a disposable origin and target checkout, never the real one.
# The fake cargo always fails, so a deploy that reaches the build stops there.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
mkdir -p "$root/target"
sandbox=$(mktemp -d "$root/target/deploy-test.XXXXXX")
trap 'rm -rf "$sandbox"' EXIT
trap 'exit 1' HUP INT TERM

export GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME='Deploy Fixture' GIT_AUTHOR_EMAIL='fixture@example.invalid'
export GIT_COMMITTER_NAME='Deploy Fixture' GIT_COMMITTER_EMAIL='fixture@example.invalid'
export GIT_CONFIG_COUNT=3
export GIT_CONFIG_KEY_0='init.defaultBranch' GIT_CONFIG_VALUE_0='master'
export GIT_CONFIG_KEY_1='commit.gpgsign' GIT_CONFIG_VALUE_1='false'
export GIT_CONFIG_KEY_2='init.templateDir' GIT_CONFIG_VALUE_2="$sandbox/empty-templates"
mkdir "$sandbox/empty-templates"

target=$sandbox/target
origin=$sandbox/origin.git
log=$sandbox/deploy.log
effects=$sandbox/effects
cargo_marker=$sandbox/cargo.calls

fail() {
    printf 'FAIL: %s\n' "$1" >&2
    if [ -f "$log" ]; then cat "$log" >&2; fi
    exit 1
}

expect_status() {
    [ "$status" = "$1" ] || fail "expected exit $1, got $status"
}

expect_head() {
    actual_head=$(git -C "$target" rev-parse HEAD)
    [ "$actual_head" = "$1" ] || fail "expected HEAD $1, got $actual_head"
}

expect_file() {
    cmp "$1" "$2" || fail "unexpected contents of $2"
}

expect_no_cargo() {
    [ ! -e "$cargo_marker" ] || fail "cargo ran unexpectedly: $(cat "$cargo_marker")"
}

expect_no_effects() {
    [ ! -e "$effects" ] || fail "install or restart ran unexpectedly: $(cat "$effects")"
}

reset_case() {
    rm -f "$log" "$effects" "$cargo_marker"
}

run_deploy() {
    status=0
    PATH="$sandbox/bin:$PATH" effects="$effects" cargo_marker="$cargo_marker" \
        target_dir="$target" "$root/deploy.sh" fixture-host \
        >"$log" 2>&1 || status=$?
}

write_fixture_ssh() {
    mkdir "$sandbox/bin"
    cat >"$sandbox/bin/ssh" <<'SSH'
#!/bin/sh
# The deploy body cds to the real checkout; send it to the disposable target.
cd() { command cd "$target_dir"; }
cargo() {
    printf 'cargo %s\n' "$*" >>"$cargo_marker"
    echo 'fixture: build failed' >&2
    return 42
}
. /dev/stdin
SSH
    printf '%s\n' '#!/bin/sh' 'echo "$0" >> "$effects"' >"$sandbox/bin/record"
    chmod +x "$sandbox/bin/ssh" "$sandbox/bin/record"
    for cmd in install systemctl systemd-run; do ln -s record "$sandbox/bin/$cmd"; done
}

create_checkout() {
    # $1 = directory, $2 = file contents, $3 = commit message
    mkdir "$1"
    git -c init.defaultBranch=master init -q "$1"
    printf '%s\n' "$2" >"$1/file.txt"
    git -C "$1" add file.txt
    git -C "$1" commit -q -m "$3"
}

advance_origin() {
    # $1 = extra line appended to file.txt upstream
    printf '%s\n' "$1" >>"$seed/file.txt"
    git -C "$seed" add file.txt
    git -C "$seed" commit -q -m "advance: $1"
    git -C "$seed" push -q "$origin" master:master
}

seed=$sandbox/seed
create_checkout "$seed" 'base' 'base'
git clone -q --bare "$seed" "$origin"
git clone -q "$origin" "$target"
write_fixture_ssh

# Clean stale master advances to origin/master, then stops at the failing build.
base_head=$(git -C "$target" rev-parse HEAD)
advance_origin 'advanced'
new_head=$(git -C "$seed" rev-parse HEAD)
printf 'base\nadvanced\n' >"$sandbox/expected.file"
reset_case
run_deploy
expect_status 42
expect_head "$new_head"
[ "$base_head" != "$new_head" ] || fail 'test setup did not advance origin'
expect_file "$sandbox/expected.file" "$target/file.txt"
grep -Fxq 'cargo build' "$cargo_marker" || fail 'cargo build was not reached'
expect_no_effects

# Dirty target is rejected before cargo; local files and HEAD stay untouched.
dirty_head=$(git -C "$target" rev-parse HEAD)
printf 'local edit\n' >>"$target/file.txt"
printf 'untracked\n' >"$target/local.txt"
printf 'base\nadvanced\nlocal edit\n' >"$sandbox/expected.dirty"
printf 'untracked\n' >"$sandbox/expected.local"
printf ' M file.txt\n?? local.txt\n' >"$sandbox/expected.status"
reset_case
run_deploy
expect_status 1
grep -Fq 'clean master checkout' "$log" || fail 'missing clean-checkout diagnostic'
expect_head "$dirty_head"
expect_file "$sandbox/expected.dirty" "$target/file.txt"
expect_file "$sandbox/expected.local" "$target/local.txt"
git -C "$target" status --porcelain >"$sandbox/actual.status"
expect_file "$sandbox/expected.status" "$sandbox/actual.status"
expect_no_cargo
expect_no_effects
rm "$target/local.txt"
git -C "$target" checkout -q -- file.txt

# Local-ahead master is rejected before cargo; its commit stays in place.
printf 'local ahead\n' >>"$target/file.txt"
git -C "$target" add file.txt
git -C "$target" commit -q -m 'local ahead'
ahead_head=$(git -C "$target" rev-parse HEAD)
printf 'base\nadvanced\nlocal ahead\n' >"$sandbox/expected.ahead"
reset_case
run_deploy
expect_status 1
grep -Fq 'outside origin/master' "$log" || fail 'missing ahead-of-origin diagnostic'
expect_head "$ahead_head"
expect_file "$sandbox/expected.ahead" "$target/file.txt"
expect_no_cargo
expect_no_effects

printf 'Deploy source fixture tests passed\n'
