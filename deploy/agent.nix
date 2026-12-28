# The PC side of the chat: lets the Trove server use this PC's model server, and
# only over Tailscale. See README.md.
self:
{ config, lib, pkgs, ... }:
let cfg = config.services.trove-agent; in {
  options.services.trove-agent = {
    enable = lib.mkEnableOption "the Trove agent";
    upstream = lib.mkOption {
      type = lib.types.str;
      example = "http://127.0.0.1:11434";
      description = "This PC's OpenAI-compatible model server: llama.cpp's llama-server, Ollama (port 11434), LM Studio.";
    };
  };
  config = lib.mkIf cfg.enable {
    networking.firewall.interfaces.tailscale0.allowedTCPPorts = [ 10533 ];
    systemd.user.services.trove-agent = {
      description = "Trove agent";
      # It watches for input on the desktop before putting the PC back to sleep.
      wantedBy = [ "graphical-session.target" ];
      after = [ "graphical-session.target" ];
      partOf = [ "graphical-session.target" ];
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
