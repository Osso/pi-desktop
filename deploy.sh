#!/bin/sh
# Build and restart the debug pi-desktop on a machine (default: this one,
# without ssh).
#
# The target builds origin/master. Never reset local work to deploy.
set -eu
host=${1:-$(uname -n)}
if [ "$host" = "$(uname -n)" ]; then run="sh -s"; else run="ssh -o BatchMode=yes $host sh -s"; fi
$run <<'EOF'
set -eu
cd /syncthing/Sync/Projects/pi-desktop
branch=$(git branch --show-current)
changes=$(git status --porcelain)
if [ "$branch" != master ] || [ -n "$changes" ]; then
    echo 'Desktop deployment requires a clean master checkout.' >&2
    git status --short --branch >&2
    exit 1
fi
git fetch -q origin
if ! git merge-base --is-ancestor HEAD origin/master; then
    echo 'Desktop master has commits outside origin/master; refusing deployment.' >&2
    exit 1
fi
git merge --ff-only origin/master
git log --oneline -1
cargo build --target-dir target
# The bar finds the icon through the desktop file named after the app_id.
install -Dm644 assets/pi-desktop.svg ~/.local/share/icons/hicolor/scalable/apps/pi-desktop.svg
install -Dm644 assets/pi-desktop.desktop ~/.local/share/applications/pi-desktop.desktop
systemctl --user stop pi-desktop-debug 2>/dev/null || true
systemd-run --user --unit pi-desktop-debug --collect \
    -E WAYLAND_DISPLAY=wayland-1 -E RUST_BACKTRACE=1 -E RUST_LOG=pi_desktop=info \
    --working-directory=/syncthing/Sync/Projects/pi-desktop \
    sh -c 'exec ./target/debug/pi-desktop > /tmp/pi-desktop.log 2>&1'
EOF
