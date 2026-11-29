#!/bin/sh
# Build and restart the debug pi-desktop on a machine (default: this one,
# without ssh).
#
# The source reaches the laptop through Syncthing, which does not sync .git.
# So this moves only the laptop's HEAD to origin/master (`git reset`, which
# writes no files) and waits until Syncthing has delivered the same files.
# Writing them with `git merge` there races Syncthing and leaves
# sync-conflict copies.
set -eu
host=${1:-$(uname -n)}
if [ "$host" = "$(uname -n)" ]; then run="sh -s"; else run="ssh -o BatchMode=yes $host sh -s"; fi
$run <<'EOF'
set -eu
cd /syncthing/Sync/Projects/pi-desktop
git fetch -q origin
git reset -q origin/master
tries=0
until [ -z "$(git status --porcelain)" ]; do
    tries=$((tries + 1))
    if [ "$tries" -gt 60 ]; then
        echo "Syncthing has not delivered origin/master after 120 s; differing files:" >&2
        git status --short >&2
        exit 1
    fi
    sleep 2
done
git log --oneline -1
cargo build 2>&1 | tail -1
# The bar finds the icon through the desktop file named after the app_id.
install -Dm644 assets/pi-desktop.svg ~/.local/share/icons/hicolor/scalable/apps/pi-desktop.svg
install -Dm644 assets/pi-desktop.desktop ~/.local/share/applications/pi-desktop.desktop
systemctl --user stop pi-desktop-debug 2>/dev/null || true
systemd-run --user --unit pi-desktop-debug --collect \
    -E WAYLAND_DISPLAY=wayland-1 -E RUST_BACKTRACE=1 -E RUST_LOG=pi_desktop=info \
    --working-directory=/syncthing/Sync/Projects/pi-desktop \
    sh -c 'exec ./target/debug/pi-desktop > /tmp/pi-desktop.log 2>&1'
EOF
