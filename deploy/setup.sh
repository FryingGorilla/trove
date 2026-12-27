#!/bin/sh
# Run on the server as root (deploy.sh copies it there): installs or updates
# Trove and publishes it to your tailnet, and only there, over HTTPS.
# For OpenRC systems such as postmarketOS and Alpine.
set -eu
cd "$(dirname "$0")"

if ! id trove-app >/dev/null 2>&1; then
	addgroup -S trove-app
	adduser -S -D -H -h /var/lib/trove -s /sbin/nologin -G trove-app trove-app
fi
install -m 755 trove /usr/local/bin/trove
install -m 755 trove.initd /etc/init.d/trove
rc-update add trove default || true
rc-service trove restart
sleep 3
rc-service trove status
wget -qO /dev/null http://127.0.0.1:8080/api/todos

tailscale serve --bg 8080
tailscale serve status
echo "Trove is installed."
