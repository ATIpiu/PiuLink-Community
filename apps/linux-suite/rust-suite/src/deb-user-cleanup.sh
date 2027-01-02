    # Only the profile owner may traverse or move user-owned files.
    if [ "$(id -u)" -eq 0 ] && command -v runuser >/dev/null 2>&1; then
      set -- runuser -u "$u" -- /bin/sh -s -- "$home"
    elif [ "$(id -u)" -eq "$uid" ]; then
      set -- /bin/sh -s -- "$home"
    else
      return 0
    fi
    "$@" <<'PIULINK_USER_CLEANUP' || true
home="$1"
umask 077
backup=""
archive() {
  [ -f "$1" ] || [ -L "$1" ] || return 0
  if [ -z "$backup" ]; then
    mkdir -p -- "$home/.local/share" || return 1
    backup=$(mktemp -d "$home/.local/share/piulink-pre-deb.XXXXXXXX") || return 1
  fi
  mv -n -- "$1" "$backup/" || return 1
}
unit="$home/.config/systemd/user/piulink-host.service"
legacy=0
if { [ -L "$unit" ] && [ ! -e "$unit" ]; } ||
   { [ -f "$unit" ] && grep -Eq '^ExecStart=[-"]*[^"]*/\.local/bin/piulink-(linux-)?host"?([[:space:]]|$)' "$unit"; }; then
  archive "$unit" && legacy=1
fi
for entry in piulink piulink-client piulink-suite-setup; do
  file="$home/.local/share/applications/$entry.desktop"
  if [ -f "$file" ] && grep -Eq '^Exec="?[^"]*/\.local/bin/piulink-(linux-client|client|suite|suite-setup)"?([[:space:]]|$)' "$file"; then
    archive "$file" && legacy=1
  fi
done
for name in piulink-host piulink-client piulink-linux-client piulink-linux-host piulink-linux-player piulink-stream-host piulink-direct piulink-suite piulink-linux; do
  link="$home/.local/bin/$name"
  if [ "$legacy" = 1 ] || { [ -L "$link" ] && [ ! -e "$link" ]; }; then
    archive "$link"
  fi
done
PIULINK_USER_CLEANUP
