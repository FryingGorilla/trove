#!/usr/bin/env bash
# Run on the PC, after its agent runs and before setup.sh: tells the server where
# the PC is, its MAC address and the shared secret.
set -euo pipefail
repo=$(dirname "$(cd "$(dirname "$0")" && pwd)")
token=${XDG_DATA_HOME:-$HOME/.local/share}/trove-agent/token
[ -s "$token" ] || { echo "No agent token yet: enable the trove agent first (README)." >&2; exit 1; }
iface=$(ip route show default | awk '{print $5; exit}')
mac=$(cat "/sys/class/net/$iface/address")
# The Tailscale address: it works without name lookups on the phone.
address=$(tailscale ip -4 | head -n 1)
printf '{"url":"http://%s:10533","token":"%s","mac":"%s"}\n' "$address" "$(cat "$token")" "$mac" |
  "${SSH:-$repo/s7/ssh.sh}" 'umask 077; cat > trove-ai.json'
echo "Paired. Now on the server: sudo sh trove-app/setup.sh"
