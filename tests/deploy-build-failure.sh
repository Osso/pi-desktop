#!/bin/sh
# A failed build on the target must leave the running Desktop alone.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
sandbox=$(mktemp -d)
trap 'rm -rf "$sandbox"' EXIT
cat > "$sandbox/ssh" <<'SSH'
#!/bin/sh
# Run the deployment body against a disposable target, not the real checkout.
cd() { :; }
git() {
    if [ "$1 $2" = 'branch --show-current' ]; then echo master; fi
}
cargo() { echo 'fixture: build failed' >&2; return 42; }
. /dev/stdin
SSH
printf '%s\n' '#!/bin/sh' 'echo "$0" >> "$effects"' > "$sandbox/record"
chmod +x "$sandbox/ssh" "$sandbox/record"
for cmd in install systemctl systemd-run; do ln -s record "$sandbox/$cmd"; done
status=0
PATH="$sandbox:$PATH" effects="$sandbox/effects" "$root/deploy.sh" fixture-host > "$sandbox/log" 2>&1 || status=$?
[ "$status" -eq 42 ] && [ ! -e "$sandbox/effects" ] || {
    cat "$sandbox/log" >&2
    echo "Expected build failure 42 and no install or restart; got $status" >&2
    exit 1
}
