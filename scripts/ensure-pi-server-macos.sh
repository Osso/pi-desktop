#!/bin/sh
# The caller checks the socket before invoking this script and waits for it afterwards.
set -eu

label=works.earendil.pi-server

fail() {
    printf 'Pi Server: %s\n' "$*" >&2
    exit 1
}

uid=$(id -u) || fail 'Cannot determine the current user ID'
[ "$uid" != 0 ] || fail 'Run as the desktop user, not root'
domain=gui/$uid
service=$domain/$label

# Return 0 for a running service, 1 for a loaded but stopped service, and
# 113 for an absent service. Other failures must not trigger installation.
service_state() {
    if output=$(LC_ALL=C launchctl print "$service" 2>&1); then
        reported_state=$(printf '%s\n' "$output" | awk '/^[[:space:]]*state = / { sub(/^[[:space:]]*state = /, ""); print; exit }')
        case $reported_state in
            running) return 0 ;;
            '') fail "Cannot determine state of $service: $output" ;;
            *) return 1 ;;
        esac
    else
        status=$?
        [ "$status" -eq 113 ] || fail "Cannot inspect $service (exit $status): $output"
        return 113
    fi
}

check_disabled() {
    overrides=$(LC_ALL=C launchctl print-disabled "$domain" 2>&1) ||
        fail "Cannot inspect disabled services in $domain: $overrides"
    override=$(printf '%s\n' "$overrides" | awk -v label="$label" '
        $1 == "\"" label "\"" && $2 == "=>" { sub(/,$/, "", $3); print $3; exit }
    ')
    case $override in
        disabled | true) fail "$service is explicitly disabled" ;;
        enabled | false | '') ;;
        *) fail "Unknown disabled override for $service: $override" ;;
    esac
}

start_loaded() {
    launchctl kickstart "$service" || fail "Cannot start $service"
}

write_plist() {
    # Read values from the environment so awk does not interpret backslashes
    # in paths as escapes. XML character references preserve whitespace.
    LC_ALL=C awk '
        function xml(value,    i, c) {
            for (i = 1; i <= length(value); i++) {
                c = substr(value, i, 1)
                if (c == "&") printf "&amp;"
                else if (c == "<") printf "&lt;"
                else if (c == ">") printf "&gt;"
                else if (c == "\"") printf "&quot;"
                else if (c == "\047") printf "&apos;"
                else if (c == "\t") printf "&#9;"
                else if (c == "\n") printf "&#10;"
                else if (c == "\r") printf "&#13;"
                else if (c ~ /[[:cntrl:]]/) exit 1
                else printf "%s", c
            }
        }
        BEGIN {
            home = ENVIRON["HOME"]
            path = home "/.local/bin:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/local/bin:/usr/local/sbin:/usr/bin:/bin:/usr/sbin:/sbin"
            if (ENVIRON["PATH"] != "") path = path ":" ENVIRON["PATH"]
            print "<?xml version=\"1.0\" encoding=\"UTF-8\"?>"
            print "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">"
            print "<plist version=\"1.0\">"
            print "<dict>"
            print "    <key>Label</key>"
            print "    <string>works.earendil.pi-server</string>"
            print "    <key>ProgramArguments</key>"
            print "    <array>"
            printf "        <string>"; xml(home "/.local/bin/pi"); print "</string>"
            print "        <string>server</string>"
            print "    </array>"
            print "    <key>RunAtLoad</key>"
            print "    <true/>"
            print "    <key>EnvironmentVariables</key>"
            print "    <dict>"
            print "        <key>PATH</key>"
            printf "        <string>"; xml(path); print "</string>"
            print "        <key>XDG_RUNTIME_DIR</key>"
            printf "        <string>"; xml(ENVIRON["XDG_RUNTIME_DIR"]); print "</string>"
            print "    </dict>"
            print "</dict>"
            print "</plist>"
        }
    ' >"$1"
}

create_plist() {
    [ -f "$HOME/.local/bin/pi" ] && [ -x "$HOME/.local/bin/pi" ] ||
        fail "Pi is not installed at $HOME/.local/bin/pi"
    case ${XDG_RUNTIME_DIR:-} in
        /*) ;;
        *) fail 'XDG_RUNTIME_DIR must be an absolute path' ;;
    esac
    mkdir -p "$agents" || fail "Cannot create $agents"
    staging=$(mktemp -d "$agents/.pi-server.XXXXXX") || fail "Cannot stage a plist in $agents"
    trap 'rm -rf "$staging"' 0
    trap 'exit 1' HUP INT TERM
    write_plist "$staging/$label.plist" || fail 'Cannot write Pi Server plist'
    # Publish the complete file atomically. ln without -f never replaces an
    # existing destination, including one created by another invocation.
    ln "$staging/$label.plist" "$agents" || fail "Cannot install $plist without replacing an existing file"
}

state=0
service_state || state=$?
[ "$state" -ne 0 ] || exit 0
check_disabled
if [ "$state" -eq 1 ]; then
    start_loaded
    exit 0
fi

case ${HOME:-} in
    /*) ;;
    *) fail 'HOME must be an absolute path' ;;
esac
agents=$HOME/Library/LaunchAgents
plist=$agents/$label.plist
if [ ! -e "$plist" ] && [ ! -L "$plist" ]; then
    create_plist
fi
launchctl bootstrap "$domain" "$plist" || fail "Cannot bootstrap $service from $plist"

# An existing custom plist might not have RunAtLoad. Check once and start
# only if necessary; the caller is responsible for waiting for the socket.
state=0
service_state || state=$?
case $state in
    0) ;;
    1)
        check_disabled
        start_loaded
        ;;
    *) fail "$service is not loaded after bootstrap" ;;
esac
