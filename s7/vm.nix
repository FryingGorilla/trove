# Throwaway NixOS VM that runs pmbootstrap, so building the phone image needs no
# root on the host. It runs /shared/guest.sh and powers off.
let
  nixpkgs = builtins.getFlake "nixpkgs";
in
(nixpkgs.lib.nixosSystem {
  system = "x86_64-linux";
  modules = [
    "${nixpkgs}/nixos/modules/virtualisation/qemu-vm.nix"
    ({ pkgs, ... }: {
      virtualisation = {
        memorySize = 8192;
        cores = 12;
        diskSize = 40000;
        graphics = false;
        # $TROVE_S7 is expanded when the VM starts
        sharedDirectories.work = { source = "$TROVE_S7"; target = "/shared"; };
      };
      users.users.builder = { isNormalUser = true; extraGroups = [ "wheel" ]; };
      security.sudo.wheelNeedsPassword = false; # inside the VM only
      boot.kernelModules = [ "loop" ];
      # ARM emulation for the chroots. Registered under the name pmbootstrap looks
      # for, with fixBinary so it works inside any chroot.
      boot.binfmt.registrations.qemu-aarch64 = {
        interpreter = "${pkgs.pkgsStatic.qemu-user}/bin/qemu-aarch64";
        magicOrExtension = ''\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00'';
        mask = ''\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff'';
        fixBinary = true;
        wrapInterpreterInShell = false;
      };
      systemd.services.build-image = {
        wantedBy = [ "multi-user.target" ];
        wants = [ "network-online.target" ];
        after = [ "network-online.target" ];
        path = with pkgs; [
          "/run/wrappers" bash git openssl python3 util-linux e2fsprogs multipath-tools
          procps gnutar gzip xz kmod iproute2
        ];
        serviceConfig = {
          User = "builder";
          StandardOutput = "file:/shared/build.log";
          StandardError = "inherit";
          ExecStart = "${pkgs.bash}/bin/bash /shared/guest.sh";
          ExecStopPost = "+${pkgs.systemd}/bin/systemctl poweroff --no-block";
        };
      };
    })
  ];
}).config.system.build.vm
