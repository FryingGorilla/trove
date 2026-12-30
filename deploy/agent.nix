# The PC side of the chat: lets the Trove server use this PC's model server, and
# only over Tailscale. It starts at boot, before anyone logs in, so that a chat
# can use a PC that was switched off. See README.md.
self:
{ config, lib, pkgs, ... }:
let cfg = config.services.trove-agent; in {
  options.services.trove-agent = {
    enable = lib.mkEnableOption "the Trove agent";
    user = lib.mkOption {
      type = lib.types.str;
      example = "alice";
      description = "The account it runs as. That account's user services start at boot.";
    };
    upstream = lib.mkOption {
      type = lib.types.str;
      example = "http://127.0.0.1:11434";
      description = "This PC's OpenAI-compatible model server: llama.cpp's llama-server, Ollama (port 11434), LM Studio.";
    };
  };
  config = lib.mkIf cfg.enable {
    networking.firewall.interfaces.tailscale0.allowedTCPPorts = [ 10533 ];

    # Its service manager then starts at boot rather than at login.
    users.users.${cfg.user}.linger = true;
    # Holding off sleep and suspending are only free to someone who is logged in.
    security.polkit.enable = true;
    security.polkit.extraConfig = ''
      polkit.addRule(function(action, subject) {
        if (subject.user == ${builtins.toJSON cfg.user} &&
            (action.id == "org.freedesktop.login1.inhibit-block-sleep" ||
             action.id == "org.freedesktop.login1.suspend")) {
          return polkit.Result.YES;
        }
        // Restarting into another mode, through the service below and no other way.
        if (subject.user == ${builtins.toJSON cfg.user} &&
            action.id == "org.freedesktop.systemd1.manage-units" &&
            action.lookup("verb") == "start" &&
            /^trove-boot@[A-Za-z0-9_-]+\.service$/.test(action.lookup("unit"))) {
          return polkit.Result.YES;
        }
      });
    '';

    # Sets the boot entry of one mode (normal, or a specialisation) for the next
    # boot only, and restarts. Only with systemd-boot.
    systemd.services."trove-boot@" = lib.mkIf config.boot.loader.systemd-boot.enable {
      description = "Restart into the %i system";
      # A rebuild must not restart the PC.
      restartIfChanged = false;
      path = [ pkgs.coreutils pkgs.jq config.systemd.package ];
      scriptArgs = "%i";
      script = ''
        system=/nix/var/nix/profiles/system
        [ "$1" = normal ] || system=$system/specialisation/$1
        init=init=$(readlink -e "$system")/init
        entry=$(bootctl list --json=short | jq -r --arg init "$init" \
          'map(select((.options // "") | split(" ") | index($init))) | first | .id // empty')
        [ -n "$entry" ] || { echo "no boot entry for $1" >&2; exit 1; }
        bootctl set-oneshot "$entry"
        systemctl reboot
      '';
      serviceConfig.Type = "oneshot";
    };

    systemd.user.services.trove-agent = {
      description = "Trove agent";
      wantedBy = [ "default.target" ];
      # Every account's service manager sees this unit, the login screen's too.
      unitConfig.ConditionUser = cfg.user;
      path = [ pkgs.bash pkgs.coreutils pkgs.swayidle config.systemd.package ];
      serviceConfig = {
        ExecStart = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/trove agent"
          + " --upstream ${cfg.upstream} --token-file %h/.local/share/trove-agent/token";
        Restart = "on-failure";
        RestartSec = 5;
      };
    };
  };
}
