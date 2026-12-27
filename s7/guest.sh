# Runs inside the build VM (see vm.nix).
set -euxo pipefail
export HOME=/home/builder
cd "$HOME"
mkdir -p pmwork .config out
echo 9 > pmwork/version
rm -rf pmaports pmbootstrap
tar -xf /shared/sources.tar # a tar, because the shared folder breaks symlinks
git -C pmaports remote set-url origin https://gitlab.nura.eco/nura/pmaports.git
cat > .config/pmbootstrap_v3.cfg <<CFG
[pmbootstrap]
aports = $HOME/pmaports
work = $HOME/pmwork
device = samsung-hero2lte
ui = console
service_manager = openrc
user = trove
hostname = trove-s7
timezone = Europe/Tallinn
ssh_keys = True
ssh_key_glob = /shared/phone_key.pub
extra_packages = tailscale
boot_size = 512
CFG
cat /proc/sys/fs/binfmt_misc/qemu-aarch64 # fails early if ARM emulation is missing
pmb() { python3 "$HOME/pmbootstrap/pmbootstrap.py" --details-to-stdout "$@"; }
pmb build --arch aarch64 linux-samsung-hero2lte
pmb build --arch aarch64 firmware-samsung-hero # Wi-Fi; archived, so not built automatically
# Downloads in the VM sometimes hit a passing DNS error; apk keeps what it got
for attempt in 1 2 3; do
  pmb install --password "$(cat /shared/password)" && break
  [ "$attempt" != 3 ]
  sleep 20
done
pmb export "$HOME/out"
ls -lL out
mkdir -p /shared/out
cp -L out/boot.img out/samsung-hero2lte.img /shared/out/
# The same packages, for the phone's own repository (see setup.sh)
rm -rf /shared/packages && mkdir -p /shared/packages
cp -r pmwork/packages/edge/aarch64 /shared/packages/
cp pmwork/config_abuild/*.pub /shared/packages/
echo IMAGE OK
