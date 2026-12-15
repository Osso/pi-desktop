#!/bin/sh
# Desktop already tried the socket. Only Maintenance manages the system unit.
set -eu

unit="pi-server@$USER.service"
if state=$(systemctl show -p ActiveState "$unit" </dev/null) && [ "$state" = ActiveState=active ]; then
    exit 0
fi

printf 'pi-server is not running. Maintenance must start %s.\n' "$unit" >&2
exit 1
