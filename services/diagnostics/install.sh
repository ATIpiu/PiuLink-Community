#!/bin/sh
# Run from a staged release containing server, both web assets, routes and units.
set -eu
cd "$(dirname "$0")"
dest=/usr/local/lib/piulink-diagnostics
config=/etc/caddy/Caddyfile
backup=$(mktemp -d /var/backups/piulink-diagnostics.XXXXXXXX)
cp -p "$config" "$backup/Caddyfile"
if [ -d "$dest" ]; then cp -a "$dest" "$backup/previous"; fi
for unit in piulink-diagnostics.socket piulink-diagnostics.service; do
    if [ -f "/etc/systemd/system/$unit" ]; then cp -p "/etc/systemd/system/$unit" "$backup/"; fi
done
rollback() {
    cp -p "$backup/Caddyfile" "$config"
    if [ -d "$backup/previous" ]; then cp -a "$backup/previous/." "$dest/"; fi
    for unit in piulink-diagnostics.service piulink-diagnostics.socket; do
        if [ -f "$backup/$unit" ]; then cp -p "$backup/$unit" "/etc/systemd/system/$unit"
        else systemctl stop "$unit" || true; rm -f "/etc/systemd/system/$unit"; fi
    done
    systemctl daemon-reload
    if [ -f "$backup/piulink-diagnostics.socket" ]; then systemctl restart piulink-diagnostics.socket piulink-diagnostics.service; fi
    systemctl reload caddy
}
trap 'rollback' EXIT
install -d -m 0755 "$dest/assets"
install -m 0755 server "$dest/server.new"
mv "$dest/server.new" "$dest/server"
install -m 0644 web.html web.js "$dest/assets/"
install -m 0644 routes.caddy "$dest/"
install -m 0755 reports.py "$dest/reports"
install -m 0644 piulink-diagnostics.service piulink-diagnostics.socket /etc/systemd/system/
python3 - "$config" <<'PY'
from pathlib import Path
import sys
f=Path(sys.argv[1])
text=f.read_text()
site='https://atipiu.org:8443 {\n'
line='    import /usr/local/lib/piulink-diagnostics/routes.caddy\n'
if text.count(site)!=1: sys.exit('Expected one existing PiuLink HTTPS site')
if line not in text: f.write_text(text.replace(site,site+line))
PY
caddy validate --config "$config" >/dev/null
systemctl daemon-reload
systemctl start piulink-diagnostics.socket
systemctl restart piulink-diagnostics.service
check=$(curl -sS -o /dev/null -w '%{http_code}' --unix-socket /run/piulink-diagnostics.sock http://localhost/piulink/v1/diagnostics)
case "$check" in
    401|405) ;;
    *) echo "Unexpected status from diagnostics socket: $check" >&2; exit 1 ;;
esac
systemctl reload caddy
url=https://atipiu.org:8443/piulink
resolve=atipiu.org:8443:127.0.0.1
caddy_check=$(curl --resolve "$resolve" -sS -o /dev/null -w '%{http_code}' "$url/v1/diagnostics")
test "$caddy_check" = "$check"
curl --resolve "$resolve" -fsS "$url/web.js" | grep 'piulink-diagnostic-events' >/dev/null
curl --resolve "$resolve" -fsS "$url/join" >/dev/null
systemctl enable piulink-diagnostics.socket piulink-diagnostics.service
trap - EXIT
printf 'Installed with backup in %s\n' "$backup"
