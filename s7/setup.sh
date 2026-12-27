#!/bin/sh
# Run on the phone as root: sudo sh trove/setup.sh (deploy.sh copies it there).
# Safe to run again. Reachable only over Tailscale and the USB cable, SSH with
# keys only, battery held at 60-70%, a warning on screen when unplugged, and the
# locally built packages protected from apk.
set -eu
cd "$(dirname "$0")"
printf 'PasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\n' \
	>/etc/ssh/sshd_config.d/10-keys-only.conf
sshd.pam -t # postmarketOS ships sshd under this name
rc-service sshd reload

# iptables has the plugins that iptables-legacy needs
apk add iptables iptables-legacy

# The 3.18 kernel has no nftables, so the stock firewall cannot load
cat >/etc/local.d/firewall.start <<'RULES'
#!/bin/sh
set -e # DROP comes last, so stopping early never locks anyone out
for ipt in iptables-legacy ip6tables-legacy; do
	$ipt -N trove 2>/dev/null || $ipt -F trove
	$ipt -C INPUT -j trove 2>/dev/null || $ipt -I INPUT -j trove
	$ipt -A trove -i lo -j ACCEPT
	$ipt -A trove -m conntrack --ctstate ESTABLISHED,RELATED -j ACCEPT
	$ipt -A trove -i tailscale0 -j ACCEPT
	$ipt -A trove -i rndis0 -j ACCEPT # USB cable: the way back in
	$ipt -A trove -p udp --dport 41641 -j ACCEPT # direct Tailscale connections
done
iptables-legacy -A trove -p icmp -j ACCEPT
iptables-legacy -A trove -p udp --dport 68 -j ACCEPT
iptables-legacy -A trove -j DROP
ip6tables-legacy -A trove -p ipv6-icmp -j ACCEPT
ip6tables-legacy -A trove -p udp --dport 546 -j ACCEPT
ip6tables-legacy -A trove -j DROP
RULES
chmod +x /etc/local.d/firewall.start
rc-update add local default 2>/dev/null || true
rc-update del nftables default 2>/dev/null || true
/etc/local.d/firewall.start

iptables-legacy -S trove

# The kernel, firmware and device packages were built on the PC. Without a
# repository that has them, `apk upgrade --available --prune` removes them.
mkdir -p /var/lib/trove-repo
rm -rf /var/lib/trove-repo/aarch64
cp -r packages/aarch64 /var/lib/trove-repo/
cp packages/*.pub /etc/apk/keys/
grep -qx /var/lib/trove-repo /etc/apk/repositories ||
	echo /var/lib/trove-repo >>/etc/apk/repositories
apk update
if apk upgrade --simulate --available --prune | grep -E 'Purging (linux|device|firmware)-'; then
	echo "The local packages are still not protected" >&2
	exit 1
fi

# Store mode, built into Samsung's kernel: runs off the charger and keeps the
# battery between 60% and 70%. It can only be switched off by a reboot.
cat >/etc/local.d/battery.start <<'BATTERY'
#!/bin/sh
echo 1 >/sys/class/power_supply/battery/store_mode
BATTERY
chmod +x /etc/local.d/battery.start
/etc/local.d/battery.start

install -m 755 unplugged /usr/local/bin/unplugged
install -m 755 unplugged.initd /etc/init.d/unplugged
rc-update add unplugged default || true
rc-service unplugged restart
sleep 3
rc-service unplugged status
echo "Setup done."
