#!/bin/sh
# Run the deployment CLI against a disposable repository and fake Cargo and RM.
set -eu
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
mkdir -p "$root/target"
sandbox=$(mktemp -d "$root/target/deploy-test.XXXXXX")
trap 'rm -rf "$sandbox"' EXIT
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null
export GIT_AUTHOR_NAME=Fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=$GIT_AUTHOR_NAME GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL
export effects="$sandbox/effects" RM_CLIENT="$sandbox/release-manager"
export PATH="$sandbox:$PATH" CARGO_TARGET_DIR="$sandbox/other"
repo="$sandbox/fixture project"
git init -q -b master "$repo"
cp "$root/deploy.sh" "$repo/"
cd "$repo"
echo committed > input
git add input deploy.sh
git commit -qm 'Desktop release fixture'
rev=$(git rev-parse HEAD)
echo modified > input
touch PLAN.md .code-index.db
sum=$(printf '{"fixture":true}\n' | sha256sum)
digest=sha256:${sum%% *}
export rev digest

cat > "$sandbox/cargo" <<'CARGO'
#!/bin/sh
set -eu
echo cargo >> "$effects"
[ "$*" = 'build --release --locked' ]
[ "$(cat input)" = committed ]
[ ! -e PLAN.md ] && [ ! -e .code-index.db ] || exit 1
if [ "$fail" = cargo ]; then exit 42; fi
mkdir -p "$CARGO_TARGET_DIR/release"
cp input "$CARGO_TARGET_DIR/release/pi-desktop"
CARGO
cat > "$RM_CLIENT" <<'RM'
#!/bin/sh
set -eu
[ "$RM_URL" = https://releases.localdomain:9443 ]
[ "$SSL_CERT_FILE" = /etc/release-manager/nas-ca.pem ]
command=$1
shift
case $command in
    manifest|publish)
        echo "$command" >> "$effects"
        if [ "$command" = publish ]; then
            [ "$1 $2" = 'aso pi-desktop' ]
            shift 2
            [ "$RM_EXPECT_DIGEST" = "$digest" ]
        fi
        [ "$#" = 4 ]
        [ "$2" = "$rev" ]
        [ "$3" = 1 ]
        [ "$4" = 'Desktop release fixture' ]
        [ "$(ls -A "$1")" = pi-desktop ]
        [ "$(stat -c %a "$1/pi-desktop")" = 755 ]
        [ "$(cat "$1/pi-desktop")" = committed ]
        if [ "$fail" = "$command" ]; then exit 43; fi
        if [ "$command" = manifest ]; then
            echo '{"fixture":true}'
        elif [ "$fail" = mismatch ]; then
            echo sha256:unexpected
        else
            echo "$digest"
        fi ;;
    run)
        action=${1#action=app.}
        echo "$action" >> "$effects"
        [ "$1 $2 $3" = "action=app.$action hostId=aso appId=pi-desktop" ]
        case $action in
            stage|activate)
                [ "$#" = 4 ]
                [ "$4" = "releaseDigest=$digest" ] ;;
            rollback|status) [ "$#" = 3 ] ;;
            *) exit 1 ;;
        esac
        if [ "$fail" = poll ]; then
            echo "Error: poll job $action-1: disconnected" >&2
            exit 44
        fi
        if [ "$fail" = "$action" ]; then
            echo "{\"id\":\"$action-1\",\"state\":\"failed\"}"
            exit 45
        fi
        echo "{\"id\":\"$action-1\",\"state\":\"succeeded\"}" ;;
    *) exit 1 ;;
esac
RM
chmod +x "$sandbox/cargo" "$RM_CLIENT"

deploy() {
    export fail=$1
    expected=$2
    calls=$3
    shift 3
    status=0
    : > "$effects"
    ./deploy.sh "$@" > "$sandbox/log" 2>&1 || status=$?
    if [ "$status" -ne "$expected" ] || [ "$(paste -sd ' ' "$effects")" != "$calls" ]; then
        cat "$sandbox/log" "$effects" >&2
        echo "Expected exit $expected and actions '$calls'; got $status" >&2
        exit 1
    fi
}

output() { grep -Fq "$1" "$sandbox/log"; }

grep -Fxq 'Exec=/home/osso/.local/libexec/pi-desktop/pi-desktop' "$root/assets/pi-desktop.desktop"
stage='cargo manifest publish stage'
deploy cargo 42 cargo
deploy manifest 43 'cargo manifest'
deploy publish 43 'cargo manifest publish'
deploy mismatch 1 'cargo manifest publish'
output sha256:unexpected
deploy stage 45 "$stage"
output '{"id":"stage-1","state":"failed"}'
deploy poll 44 "$stage"
output 'Error: poll job stage-1: disconnected'
deploy ok 0 "$stage" --stage-only
output "$digest"
output stage-1
deploy ok 0 activate --activate "$digest"
output "$digest"
output activate-1
deploy ok 0 "$stage activate"
output stage-1
output activate-1
deploy ok 0 rollback --rollback
deploy ok 0 status --status
deploy ok 2 '' --activate sha256:bad
deploy ok 2 '' --stage-only extra
[ "$(cat input)" = modified ]
