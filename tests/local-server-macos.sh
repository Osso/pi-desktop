#!/bin/sh
# Exercise the embedded script without contacting a live launchd or Pi Server.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
sandbox=$(mktemp -d)
trap 'rm -rf "$sandbox"' 0
mkdir "$sandbox/bin"
script=$(cat "$root/scripts/ensure-pi-server-macos.sh")

cat >"$sandbox/bin/id" <<'SH'
#!/bin/sh
[ "$*" = '-u' ] || exit 99
printf '%s\n' "${fake_uid:-501}"
SH
cat >"$sandbox/bin/launchctl" <<'SH'
#!/bin/sh
set -eu
label=works.earendil.pi-server
domain=gui/501
service=$domain/$label
printf '%s\n' "$1" >> "$trace"
case $1 in
    print)
        [ "$#" -eq 2 ] && [ "$2" = "$service" ] || exit 99
        case $scenario in
            running) state=running ;;
            stopped|kickstart-error|disabled-loaded) state='not running' ;;
            bad-state) echo 'fixture: malformed status'; exit 0 ;;
            print-error) echo 'fixture: print denied' >&2; exit 77 ;;
            *)
                if [ ! -e "$trace.bootstrapped" ] || [ "$scenario" = absent-after-bootstrap ]; then
                    echo 'fixture: service not found' >&2
                    exit 113
                fi
                case $scenario in
                    existing-stopped) state='not running' ;;
                    *) state=running ;;
                esac
                ;;
        esac
        printf '%s = {\n\tstate = %s\n}\n' "$service" "$state"
        ;;
    print-disabled)
        [ "$#" -eq 2 ] && [ "$2" = "$domain" ] || exit 99
        printf 'disabled services = {\n'
        case $scenario in
            disabled|disabled-loaded) printf '\t"%s" => disabled\n' "$label" ;;
            disabled-boolean) printf '\t"%s" => true\n' "$label" ;;
            enabled) printf '\t"%s" => enabled\n' "$label" ;;
            override-error) echo 'fixture: override denied' >&2; exit 78 ;;
            *) printf '\t"unrelated.service" => disabled\n' ;;
        esac
        echo '}'
        ;;
    bootstrap)
        [ "$#" -eq 3 ] && [ "$2" = "$domain" ] &&
            [ "$3" = "$HOME/Library/LaunchAgents/$label.plist" ] && [ -f "$3" ] || exit 99
        if [ "$scenario" = bootstrap-error ]; then
            echo 'fixture: bootstrap failed' >&2
            exit 79
        fi
        touch "$trace.bootstrapped"
        ;;
    kickstart)
        [ "$#" -eq 2 ] && [ "$2" = "$service" ] || exit 99
        if [ "$scenario" = kickstart-error ]; then
            echo 'fixture: kickstart failed' >&2
            exit 80
        fi
        ;;
    *) exit 99 ;;
esac
SH
# Simulate another installer publishing its plist just before our link.
real_ln=$(command -v ln)
cat >"$sandbox/bin/ln" <<'SH'
#!/bin/sh
set -eu
if [ "$scenario" = collision ]; then
    cp "$original_plist" "$2/${1##*/}"
fi
exec "$real_ln" "$@"
SH
chmod +x "$sandbox/bin/id" "$sandbox/bin/launchctl" "$sandbox/bin/ln"

label=works.earendil.pi-server
# Paths containing spaces, non-ASCII, XML characters and backslashes.
odd_path='a & <b> "c" '\''d'\'' \ café'
caller_path=$sandbox/bin:$PATH

fixture() {
    scenario=$1
    home=$sandbox/$scenario/$odd_path
    runtime=$home/runtime
    plist=$home/Library/LaunchAgents/$label.plist
    trace=$sandbox/$scenario.trace
    mkdir -p "$home"
}

install_fake_pi() {
    mkdir -p "$home/.local/bin"
    # The helper must not execute Pi itself.
    printf '#!/bin/sh\nprintf "unexpected Pi execution\\n" >> "$trace"\nexit 99\n' >"$home/.local/bin/pi"
    chmod +x "$home/.local/bin/pi"
}

install_existing_plist() {
    mkdir -p "$(dirname "$plist")"
    cp "$sandbox/original.plist" "$plist"
}

invoke() {
    expected_status=$1
    expected_trace=$2
    status=0
    HOME="$home" PATH="$caller_path" XDG_RUNTIME_DIR="$runtime" trace="$trace" scenario="$scenario" \
        real_ln="$real_ln" original_plist="$sandbox/original.plist" \
        /bin/sh -c "$script" pi-desktop >"$trace.out" 2>&1 || status=$?
    if [ "$status" -ne "$expected_status" ] ||
        [ "$(cat "$trace" 2>/dev/null || :)" != "$expected_trace" ]; then
        printf 'FAIL: %s (exit %s, expected %s)\n' "$scenario" "$status" "$expected_status" >&2
        cat "$trace.out" >&2
        [ ! -e "$trace" ] || cat "$trace" >&2
        exit 1
    fi
}

assert_error() {
    grep -F "$1" "$trace.out" >/dev/null || {
        printf 'FAIL: %s did not report %s\n' "$scenario" "$1" >&2
        cat "$trace.out" >&2
        exit 1
    }
}

fixture running
invoke 0 'print'
[ ! -s "$trace.out" ]
[ ! -e "$home/Library" ]

fixture stopped
invoke 0 'print
print-disabled
kickstart'
[ ! -e "$home/Library" ]

fixture cold
install_fake_pi
invoke 0 'print
print-disabled
bootstrap
print'
# Validate the real generated XML and the exact argument and environment values.
python3 - "$plist" "$home" "$runtime" "$caller_path" <<'PY'
import plistlib
import sys

filename, home, runtime, caller_path = sys.argv[1:]
with open(filename, 'rb') as stream:
    plist = plistlib.load(stream)
assert plist['Label'] == 'works.earendil.pi-server'
assert plist['ProgramArguments'] == [home + '/.local/bin/pi', 'server']
assert plist['RunAtLoad'] is True
assert plist['EnvironmentVariables']['XDG_RUNTIME_DIR'] == runtime
path = plist['EnvironmentVariables']['PATH'].split(':')
for directory in (home + '/.local/bin', '/opt/homebrew/bin', '/usr/local/bin', '/usr/bin', '/bin', '/usr/sbin', '/sbin'):
    assert directory in path, directory
assert path[-len(caller_path.split(':')):] == caller_path.split(':')
PY
# Reuse a valid plist with a different executable and without RunAtLoad.
python3 - "$sandbox/original.plist" <<'PY'
import plistlib
import sys

with open(sys.argv[1], 'wb') as stream:
    plistlib.dump({'Label': 'works.earendil.pi-server', 'ProgramArguments': ['/custom/pi', 'server']}, stream)
PY

fixture existing-stopped
install_existing_plist
# The caller resolves custom runtime paths. The existing plist is not rewritten.
runtime=''
invoke 0 'print
print-disabled
bootstrap
print
print-disabled
kickstart'
cmp "$plist" "$sandbox/original.plist"
[ ! -e "$home/.local" ]

fixture enabled
install_existing_plist
invoke 0 'print
print-disabled
bootstrap
print'
cmp "$plist" "$sandbox/original.plist"

for scenario in disabled disabled-boolean; do
    fixture "$scenario"
    invoke 1 'print
print-disabled'
    assert_error 'explicitly disabled'
    [ ! -e "$home/Library" ]
done

fixture disabled-loaded
invoke 1 'print
print-disabled'
assert_error 'explicitly disabled'

fixture collision
install_fake_pi
invoke 1 'print
print-disabled'
assert_error 'without replacing an existing file'
cmp "$plist" "$sandbox/original.plist"
for staging in "${plist%/*}"/.pi-server.*; do
    [ ! -e "$staging" ]
done

fixture print-error
invoke 1 'print'
assert_error 'fixture: print denied'
[ ! -e "$home/Library" ]

fixture bad-state
invoke 1 'print'
assert_error 'Cannot determine state'

fixture override-error
invoke 1 'print
print-disabled'
assert_error 'fixture: override denied'
[ ! -e "$home/Library" ]

fixture missing-pi
invoke 1 'print
print-disabled'
assert_error 'Pi is not installed'
[ ! -e "$home/Library" ]

fixture invalid-runtime
install_fake_pi
runtime=relative
invoke 1 'print
print-disabled'
assert_error 'XDG_RUNTIME_DIR must be an absolute path'
[ ! -e "$home/Library" ]

fixture bootstrap-error
install_existing_plist
invoke 1 'print
print-disabled
bootstrap'
assert_error 'Cannot bootstrap'
cmp "$plist" "$sandbox/original.plist"

fixture absent-after-bootstrap
install_existing_plist
invoke 1 'print
print-disabled
bootstrap
print'
assert_error 'not loaded after bootstrap'

fixture kickstart-error
invoke 1 'print
print-disabled
kickstart'
assert_error 'Cannot start'

fixture root
fake_uid=0 invoke 1 ''
assert_error 'not root'
printf 'macOS local server fixtures passed\n'
