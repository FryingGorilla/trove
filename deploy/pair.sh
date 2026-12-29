#!/usr/bin/env bash
# Run on the PC, after its agent runs: asks the server to take this PC as a
# model server. Then say yes in Trove, on Home.
#   deploy/pair.sh [https://name.tailnet.ts.net]
set -euo pipefail
token=${XDG_DATA_HOME:-$HOME/.local/share}/trove-agent/token
[ -s "$token" ] || { echo "No agent token yet: enable the trove agent first (README)." >&2; exit 1; }
server=${1:-}
if [ -z "$server" ]; then
  name=$(tailscale status --json | sed -n 's/.*"DNSName": *"\(trove-s7\.[^"]*\)\.".*/\1/p' | head -n 1)
  [ -n "$name" ] || { echo "Say where the server is: deploy/pair.sh https://name.tailnet.ts.net" >&2; exit 1; }
  server=https://$name
fi
iface=$(ip route show default | awk '{print $5; exit}')
mac=$(cat "/sys/class/net/$iface/address")
# The Tailscale address: it works without name lookups on the server.
address=$(tailscale ip -4 | head -n 1)
name=$(printf %s "${HOSTNAME:-pc}" | tr -cd 'A-Za-z0-9_.-' | cut -c 1-40)
# The token goes in on stdin, so it is not in the process list.
answer=$(printf '{"name":"%s","url":"http://%s:10533","token":"%s","mac":"%s"}' \
  "$name" "$address" "$(cat "$token")" "$mac" |
  curl -sS --fail-with-body -H 'content-type: application/json' --data-binary @- "$server/api/pair")
case $answer in
  *'"paired":true'*) echo "Already paired." ;;
  *) echo "Asked. Now open $server and press Pair, on Home under “Waiting for your yes”." ;;
esac
