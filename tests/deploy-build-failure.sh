#!/bin/sh
# Use disposable Git and Cargo projects. Never install or restart Desktop.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
mkdir -p "$root/target"
sandbox=$(mktemp -d "$root/target/deploy-test.XXXXXX")
trap 'rm -rf "$sandbox"' EXIT
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME=Fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
export target_dir="$sandbox/target" effects="$sandbox/effects"
origin="$sandbox/origin"
git init -q -b master "$origin"
echo base > "$origin/file"
mkdir "$origin/src"
printf '[package]\nname="pi-desktop"\nversion="0.1.0"\nedition="2024"\n' > "$origin/Cargo.toml"
echo 'fn main() { println!("fresh"); }' > "$origin/src/main.rs"
printf '/target/\n/Cargo.lock\n' > "$origin/.gitignore"
git -C "$origin" add file Cargo.toml src .gitignore
git -C "$origin" commit -qm base
git clone -q "$origin" "$target_dir"
echo advanced > "$origin/file"
git -C "$origin" commit -qam advanced

cat > "$sandbox/ssh" <<'SSH'
#!/bin/sh
cd() { command cd "$target_dir"; }
if [ -z "${real_build:-}" ]; then
    cargo() { echo cargo >> "$effects"; return 42; }
fi
. /dev/stdin
SSH
printf '%s\n' '#!/bin/sh' 'echo "$0" >> "$effects"' > "$sandbox/record"
chmod +x "$sandbox/ssh" "$sandbox/record"
for cmd in install systemctl systemd-run; do ln -s record "$sandbox/$cmd"; done

deploy() {
    status=0
    : > "$effects"
    PATH="$sandbox:$PATH" "$root/deploy.sh" fixture-host > "$sandbox/log" 2>&1 || status=$?
    if [ "$status" -ne "$1" ] || [ "$(cat "$effects")" != "$2" ]; then
        cat "$sandbox/log" "$effects" >&2
        echo "Expected exit $1 and actions '$2'; got $status" >&2
        exit 1
    fi
}

# Local changes must survive even when origin has advanced.
base=$(git -C "$target_dir" rev-parse HEAD)
echo local > "$target_dir/file"
deploy 1 ''
[ "$(git -C "$target_dir" rev-parse HEAD)" = "$base" ]
[ "$(cat "$target_dir/file")" = local ]
git -C "$target_dir" restore file

# Only a clean fast-forward reaches Cargo. Its failure prevents installation.
deploy 42 cargo
[ "$(git -C "$target_dir" rev-parse HEAD)" = "$(git -C "$origin" rev-parse HEAD)" ]
cmp "$target_dir/file" "$origin/file"

# A custom Cargo output directory must not leave the launcher using an old build.
real_build=1 CARGO_TARGET_DIR="$sandbox/other" deploy 0 "$sandbox/install
$sandbox/install
$sandbox/systemctl
$sandbox/systemd-run"
[ "$("$target_dir/target/debug/pi-desktop")" = fresh ]

git -C "$target_dir" commit -qm local --allow-empty
ahead=$(git -C "$target_dir" rev-parse HEAD)
deploy 1 ''
[ "$(git -C "$target_dir" rev-parse HEAD)" = "$ahead" ]
