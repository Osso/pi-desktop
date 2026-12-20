#!/bin/sh
# Publish the committed Pi Desktop release or operate on an existing release.
set -eu
client=${RM_CLIENT:-/opt/release-manager/bin/release-manager}
export RM_URL=https://releases.localdomain:9443 SSL_CERT_FILE=/etc/release-manager/nas-ca.pem

usage() {
    echo 'Usage: ./deploy.sh [--stage-only | --activate sha256:DIGEST | --rollback | --status]' >&2
    exit 2
}

# Stream terminal job JSON and polling errors unchanged. Never repeat a signed call.
job() {
    "$client" run "action=app.$1" hostId=aso appId=pi-desktop ${2:+"releaseDigest=$2"}
}

case ${1-} in
    --activate)
        [ "$#" -eq 2 ] || usage
        case $2 in
            sha256:*) hex=${2#sha256:} ;;
            *) usage ;;
        esac
        [ "${#hex}" -eq 64 ] || usage
        case $hex in *[!0-9a-f]*) usage ;; esac
        echo "Activating $2"
        job activate "$2"
        exit ;;
    --rollback|--status)
        [ "$#" -eq 1 ] || usage
        job "${1#--}"
        exit ;;
    --stage-only) [ "$#" -eq 1 ] || usage ;;
    '') [ "$#" -eq 0 ] || usage ;;
    *) usage ;;
esac

cd -- "$(dirname -- "$0")"
rev=$(git rev-parse HEAD)
changes=$(git log -1 --format=%s "$rev")
mkdir -p target
work=$(mktemp -d "$PWD/target/deploy.XXXXXX")
trap 'rm -rf "$work"' EXIT
tree=$work/tree
mkdir "$tree" "$work/src"
git archive --output="$work/source.tar" "$rev"
tar -xf "$work/source.tar" -C "$work/src"
export CARGO_TARGET_DIR="$PWD/target"
(cd "$work/src" && cargo build --release --locked)
install -m 0755 "$CARGO_TARGET_DIR/release/pi-desktop" "$tree/pi-desktop"

"$client" manifest "$tree" "$rev" 1 "$changes" > "$work/manifest.json"
sum=$(sha256sum < "$work/manifest.json")
digest=sha256:${sum%% *}
echo "Release $rev $digest"
published=$(RM_EXPECT_DIGEST=$digest "$client" publish aso pi-desktop "$tree" "$rev" 1 "$changes")
if [ "$published" != "$digest" ]; then
    echo "Unexpected published digest: $published (expected $digest)" >&2
    exit 1
fi
job stage "$digest"
if [ "$#" -eq 0 ]; then
    job activate "$digest"
fi
