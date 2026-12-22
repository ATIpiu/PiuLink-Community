set -eu
cd /root/assist-v01
test ! -e /etc/nginx/conf.d/piulink-assist.conf
test ! -e /etc/piulink-assist.env
umask 077
read -r secret
test "${#secret}" = 64
printf 'ASSIST_KEY=%s\n' "$secret" >/etc/piulink-assist.env
unset secret
install -m755 relay /usr/local/bin/piulink-assist-relay
install -m644 assist.service /etc/systemd/system/piulink-assist.service
systemctl daemon-reload
systemctl enable --now piulink-assist
sleep 1
curl -fsS http://127.0.0.1:5187/health
install -m644 assist.conf /etc/nginx/conf.d/piulink-assist.conf
nginx -t && systemctl reload nginx
sleep 1
curl -fsS --resolve 47.93.41.226:443:127.0.0.1 https://47.93.41.226/assist/v1/health
