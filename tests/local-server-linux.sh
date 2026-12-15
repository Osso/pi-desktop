#!/bin/sh
# Linux helper is read-only. It must run exactly
#   systemctl show -p ActiveState pi-server@$USER.service
# (no --user), succeed only on ActiveState=active, and otherwise fail with a
# 'not running' + 'Maintenance' diagnostic without writing files or starting
# anything.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
script=$(cat "$root/scripts/ensure-pi-server-linux.sh")
sandbox=$(mktemp -d)
trap 'rm -rf "$sandbox"' 0
trap 'exit 1' HUP INT TERM

USER=alice
export USER

mkdir "$sandbox/bin"
cat >"$sandbox/bin/systemctl" <<'FAKE'
#!/bin/sh
set -eu
printf '%s\n' "$*" >>"$calls"
# The helper must not pass Desktop's stdin through to the manager.
if IFS= read -r line; then exit 91; fi
if [ "$*" != "show -p ActiveState pi-server@${USER}.service" ]; then
    printf 'fixture: unexpected systemctl arguments: %s\n' "$*" >&2
    exit 90
fi
if [ -n "$fixture_output" ]; then
    printf '%s\n' "$fixture_output"
fi
if [ -n "$fixture_stderr" ]; then
    printf '%s\n' "$fixture_stderr" >&2
fi
exit "$fixture_status"
FAKE
chmod +x "$sandbox/bin/systemctl"
PATH=$sandbox/bin:$PATH
export PATH

printf 'Desktop stdin must not be read\n' >"$sandbox/input"
expected_call="show -p ActiveState pi-server@$USER.service"

fail() {
    printf 'FAIL (%s): %s\n' "$name" "$*" >&2
    if [ -f "$log" ]; then cat "$log" >&2; fi
    exit 1
}

setup_case() {
    name=$1
    fixture_output=$2
    fixture_status=${3:-0}
    fixture_stderr=${4:-}
    unset XDG_CONFIG_HOME
    HOME=$sandbox/$name/home
    calls=$sandbox/$name/calls
    log=$sandbox/$name/log
    mkdir -p "$HOME"
    : >"$calls"
    export HOME calls fixture_output fixture_status fixture_stderr
}

run_helper() {
    status=0
    /bin/sh -c "$script" pi-desktop <"$sandbox/input" >"$log" 2>&1 || status=$?
}

expect_success() {
    [ "$status" = 0 ] || fail "expected success, got $status"
}

expect_not_running() {
    [ "$status" != 0 ] || fail 'expected failure'
    grep -Fq -- 'not running' "$log" || fail 'missing diagnostic: not running'
    grep -Fq -- 'Maintenance' "$log" || fail 'missing diagnostic: Maintenance'
}

expect_calls() {
    printf '%s\n' "$expected_call" >"$sandbox/expected.calls"
    diff -u "$sandbox/expected.calls" "$calls" || fail 'unexpected manager calls'
}

expect_no_writes() {
    [ -z "$(ls -A "$HOME")" ] || fail 'helper wrote into HOME'
}

setup_case active 'ActiveState=active'
run_helper
expect_success
expect_calls
expect_no_writes

setup_case inactive 'ActiveState=inactive'
run_helper
expect_not_running
expect_calls
expect_no_writes

# A missing unit can also return ActiveState=inactive, covered above.
setup_case empty-reply ''
run_helper
expect_not_running
expect_calls
expect_no_writes

setup_case failed 'ActiveState=failed'
run_helper
expect_not_running
expect_calls
expect_no_writes

setup_case systemctl-error '' 1 'fixture: show failed'
run_helper
expect_not_running
expect_calls
expect_no_writes

printf 'Linux local-server helper tests passed\n'
