#!/usr/bin/env bash
# Log in to the S7 over Tailscale. Over the USB cable: HOST=172.16.42.1 s7/ssh.sh
exec ssh -t -i ~/.ssh/trove_s7 -o IdentitiesOnly=yes \
  -o UserKnownHostsFile="$HOME/.local/share/trove-s7/known_hosts" \
  -o HostKeyAlias=trove-s7 "trove@${HOST:-trove-s7}" "$@"
