#!/bin/sh
# The parts of Tailscale the tablet uses. The rest is left out of the program.
exec go run tailscale.com/cmd/featuretags --tsnet --min \
  --add=androidbin,androiddns,nattraversal,udptransport,portmapper,dns,dnsresolvecache,cachenetmap,health,ipnbus,bakedroots,gro
