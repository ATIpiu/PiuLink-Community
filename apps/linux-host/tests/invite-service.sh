#!/usr/bin/env bash
set -euo pipefail

host_app=${1:?Pass the path to the Release PiuLink.Host.Linux.dll}
profile=$(mktemp -d)
trap 'rm -rf -- "$profile"' EXIT
export PIULINK_DATA="$profile"

host() { dotnet "$host_app" "$@"; }
official=$(host invite-service)
[[ "$official" == 'https://atipiu.org:8443/piulink/' ]]
[[ ! -e "$profile/invite-service" ]]
[[ $(host invite-service 'https://example.test:8443') == 'https://example.test:8443/piulink/' ]]
[[ $(host invite-service) == 'https://example.test:8443/piulink/' ]]
[[ $(stat -c '%a' "$profile/invite-service") == 600 ]]

if host invite-service 'http://example.test' >/dev/null 2>&1; then
    echo 'Insecure provider accepted.' >&2
    exit 1
fi
printf '%064d' 0 > "$profile/invite.key"
if host invite-service official >/dev/null 2>&1; then
    echo 'Provider changed while an invitation was active.' >&2
    exit 1
fi
[[ $(host invite-service) == 'https://example.test:8443/piulink/' ]]
host invite-off >/dev/null
[[ $(host invite-service official) == "$official" ]]
[[ $(host invite-service) == "$official" ]]
printf '%s\n' 'PASS Linux Host invitation provider settings'
