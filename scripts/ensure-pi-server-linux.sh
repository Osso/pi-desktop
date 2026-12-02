#!/bin/sh
# The Desktop checks the daemon socket before and after this helper.
set -eu

fail() {
    printf 'pi-desktop: %s\n' "$*" >&2
    exit 1
}

manager() {
    systemctl --user --no-pager --no-ask-password "$@" </dev/null
}

create_unit() (
    case ${HOME:-} in
        /*) ;;
        *) fail 'HOME must be an absolute path' ;;
    esac
    config_home=${XDG_CONFIG_HOME:-"$HOME/.config"}
    case $config_home in
        /*) ;;
        *) fail 'XDG_CONFIG_HOME must be an absolute path' ;;
    esac
    unit_dir=$config_home/systemd/user
    unit=$unit_dir/pi-server.service

    if [ -e "$unit" ] || [ -L "$unit" ]; then
        fail "Refusing to replace existing unit: $unit"
    fi
    pi=$HOME/.local/bin/pi
    if [ ! -f "$pi" ] || [ ! -x "$pi" ]; then
        fail "Pi executable is not installed or executable: $pi"
    fi

    umask 077
    mkdir -p -- "$unit_dir" || fail "Cannot create user unit directory: $unit_dir"
    temp=$(mktemp "$unit_dir/.pi-server.service.XXXXXX") || fail "Cannot create temporary unit in: $unit_dir"
    trap 'rm -f -- "$temp"' 0
    trap 'exit 1' HUP INT TERM
    cat >"$temp" <<'UNIT' || fail "Cannot write temporary unit: $temp"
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
    # Publish the complete file atomically, without following or replacing a target.
    ln -T -- "$temp" "$unit" || fail "Cannot create unit without replacing an existing path: $unit"
)

unit_name=pi-server.service
status=0
states=$(manager show --property=LoadState --property=ActiveState "$unit_name") || status=$?
load_state=
active_state=
while IFS='=' read -r property value; do
    case $property in
        LoadState) load_state=$value ;;
        ActiveState) active_state=$value ;;
    esac
done <<EOF
$states
EOF
# A missing unit can be reported with a nonzero systemctl exit status.
if [ "$status" -ne 0 ] && [ "$load_state" != not-found ]; then
    fail "Cannot inspect $unit_name (systemctl exit $status)"
fi
case $load_state in
    masked) fail "$unit_name is masked; refusing to start it" ;;
    loaded | not-found) ;;
    *) fail "Cannot use $unit_name (LoadState=${load_state:-unknown})" ;;
esac
[ -n "$active_state" ] || fail "Cannot determine active state of $unit_name"
case $active_state in
    active | activating) exit 0 ;;
esac

if [ "$load_state" = not-found ]; then
    create_unit || exit 1
    manager daemon-reload || fail 'Cannot reload the user systemd manager'
fi
manager start "$unit_name" || fail "Cannot start $unit_name"
