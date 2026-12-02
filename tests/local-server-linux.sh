#!/bin/sh
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
script=$(cat "$root/scripts/ensure-pi-server-linux.sh")
sandbox=$(mktemp -d)
trap 'rm -rf "$sandbox"' 0
trap 'exit 1' HUP INT TERM

mkdir "$sandbox/bin"
cat >"$sandbox/bin/systemctl" <<'FAKE'
#!/bin/sh
set -eu
[ "$1 $2 $3" = '--user --no-pager --no-ask-password' ] || exit 90
shift 3
# The helper must not pass Desktop's stdin through to the manager.
if IFS= read -r line; then exit 91; fi
printf '%s\n' "$*" >> "$calls"
case "$*" in
    'show --property=LoadState --property=ActiveState pi-server.service')
        if [ -n "$load_state" ]; then
            printf 'LoadState=%s\nActiveState=%s\n' "$load_state" "$active_state"
        fi
        [ "$show_status" = 0 ] || echo 'fixture: show failed' >&2
        exit "$show_status"
        ;;
    daemon-reload)
        [ -f "$unit" ] || exit 92
        [ "$reload_status" = 0 ] || echo 'fixture: reload failed' >&2
        exit "$reload_status"
        ;;
    'start pi-server.service')
        [ "$start_status" = 0 ] || echo 'fixture: start failed' >&2
        exit "$start_status"
        ;;
    *) exit 93 ;;
esac
FAKE
chmod +x "$sandbox/bin/systemctl"
PATH=$sandbox/bin:$PATH
export PATH

cat >"$sandbox/expected.service" <<'UNIT'
[Unit]
Description=Pi session server

[Service]
Type=simple
ExecStart=%h/.local/bin/pi server
Restart=on-failure
KillMode=control-group

[Install]
WantedBy=default.target
UNIT
printf 'Desktop stdin must not be read\n' >"$sandbox/input"
show='show --property=LoadState --property=ActiveState pi-server.service'
start='start pi-server.service'

fail() {
    printf 'FAIL (%s): %s\n' "$name" "$*" >&2
    if [ -f "$log" ]; then cat "$log" >&2; fi
    exit 1
}

setup_case() {
    name=$1
    load_state=$2
    active_state=$3
    show_status=${4:-0}
    reload_status=0
    start_status=0
    HOME=$sandbox/$name/home
    unset XDG_CONFIG_HOME
    unit=$HOME/.config/systemd/user/pi-server.service
    calls=$sandbox/$name/calls
    log=$sandbox/$name/log
    mkdir -p "$HOME"
    : >"$calls"
    export HOME unit calls load_state active_state show_status reload_status start_status
}

install_pi() {
    mkdir -p "$HOME/.local/bin"
    printf '#!/bin/sh\nexit 0\n' >"$HOME/.local/bin/pi"
    chmod +x "$HOME/.local/bin/pi"
}

existing_unit() {
    mkdir -p "$(dirname -- "$unit")"
    printf 'Custom existing unit\n' >"$unit"
    cp "$unit" "$unit.expected"
}

run_helper() {
    status=0
    /bin/sh -c "$script" pi-desktop <"$sandbox/input" >"$log" 2>&1 || status=$?
}

expect_success() {
    [ "$status" = 0 ] || fail "expected success, got $status"
}

expect_failure() {
    [ "$status" != 0 ] || fail 'expected failure'
    grep -Fq -- "$1" "$log" || fail "missing diagnostic: $1"
}

expect_calls() {
    printf '%s\n' "$@" >"$sandbox/expected.calls"
    diff -u "$sandbox/expected.calls" "$calls" || fail 'unexpected manager calls'
}

expect_created() {
    cmp "$sandbox/expected.service" "$unit" || fail 'wrong unit contents'
    # No temporary file or enablement links should remain.
    set -- "$(dirname -- "$unit")"/* "$(dirname -- "$unit")"/.[!.]*
    [ "$#" = 2 ] && [ "$1" = "$unit" ] && [ ! -e "$2" ] && [ ! -L "$2" ] || fail 'unexpected files in unit directory'
}

setup_case active loaded active
existing_unit
run_helper
expect_success
expect_calls "$show"
cmp "$unit.expected" "$unit" || fail 'active unit changed'

setup_case activating loaded activating
existing_unit
run_helper
expect_success
expect_calls "$show"
cmp "$unit.expected" "$unit" || fail 'activating unit changed'

setup_case disabled loaded inactive
existing_unit
run_helper
expect_success
expect_calls "$show" "$start"
cmp "$unit.expected" "$unit" || fail 'existing disabled unit changed'

setup_case masked masked inactive
mkdir -p "$(dirname -- "$unit")"
ln -s /dev/null "$unit"
install_pi
run_helper
expect_failure 'masked'
expect_calls "$show"
[ "$(readlink "$unit")" = /dev/null ] || fail 'mask changed'

setup_case missing-pi not-found inactive 1
run_helper
expect_failure 'Pi executable is not installed or executable'
expect_calls "$show"
[ ! -e "$HOME/.config" ] || fail 'configuration created without Pi'

setup_case non-executable-pi not-found inactive
install_pi
chmod -x "$HOME/.local/bin/pi"
run_helper
expect_failure 'Pi executable is not installed or executable'
expect_calls "$show"
[ ! -e "$HOME/.config" ] || fail 'configuration created without executable Pi'

setup_case missing-unit not-found inactive 1
install_pi
run_helper
expect_success
expect_calls "$show" daemon-reload "$start"
expect_created

setup_case custom-config not-found inactive
XDG_CONFIG_HOME=$sandbox/$name/custom\ config
export XDG_CONFIG_HOME
unit=$XDG_CONFIG_HOME/systemd/user/pi-server.service
install_pi
run_helper
expect_success
expect_calls "$show" daemon-reload "$start"
expect_created
[ ! -e "$HOME/.config" ] || fail 'default config changed despite XDG_CONFIG_HOME'

setup_case conflicting-file not-found inactive
install_pi
existing_unit
run_helper
expect_failure 'Refusing to replace existing unit'
expect_calls "$show"
cmp "$unit.expected" "$unit" || fail 'conflicting unit changed'

setup_case conflicting-symlink not-found inactive
install_pi
mkdir -p "$(dirname -- "$unit")"
ln -s "$sandbox/missing-target" "$unit"
run_helper
expect_failure 'Refusing to replace existing unit'
expect_calls "$show"
[ "$(readlink "$unit")" = "$sandbox/missing-target" ] || fail 'dangling symlink changed'
[ ! -e "$sandbox/missing-target" ] || fail 'symlink target created'

setup_case concurrent-unit not-found inactive
install_pi
real_ln=$(command -v ln)
export real_ln
mkdir "$sandbox/race-bin"
cat >"$sandbox/race-bin/ln" <<'FAKE'
#!/bin/sh
set -eu
[ "$#" = 4 ] && [ "$4" = "$unit" ] || exit 94
printf 'Concurrent unit\n' > "$unit"
exec "$real_ln" "$@"
FAKE
chmod +x "$sandbox/race-bin/ln"
original_path=$PATH
PATH=$sandbox/race-bin:$PATH
run_helper
PATH=$original_path
expect_failure 'Cannot create unit without replacing an existing path'
expect_calls "$show"
printf 'Concurrent unit\n' >"$sandbox/concurrent.service"
cmp "$sandbox/concurrent.service" "$unit" || fail 'concurrent unit changed'
set -- "$(dirname -- "$unit")"/.[!.]*
[ "$#" = 1 ] && [ ! -e "$1" ] || fail 'temporary unit left after failed publication'

setup_case manager-failure '' '' 1
install_pi
run_helper
expect_failure 'Cannot inspect pi-server.service'
expect_failure 'fixture: show failed'
expect_calls "$show"
[ ! -e "$HOME/.config" ] || fail 'configuration created when inspection failed'

setup_case invalid-unit error inactive
install_pi
run_helper
expect_failure 'LoadState=error'
expect_calls "$show"
[ ! -e "$HOME/.config" ] || fail 'configuration created for invalid unit'

setup_case reload-failure not-found inactive
install_pi
reload_status=1
run_helper
expect_failure 'Cannot reload the user systemd manager'
expect_failure 'fixture: reload failed'
expect_calls "$show" daemon-reload
expect_created

setup_case start-failure loaded failed
existing_unit
start_status=1
run_helper
expect_failure 'Cannot start pi-server.service'
expect_failure 'fixture: start failed'
expect_calls "$show" "$start"
cmp "$unit.expected" "$unit" || fail 'failed existing unit changed'

printf 'Linux local-server helper tests passed\n'
