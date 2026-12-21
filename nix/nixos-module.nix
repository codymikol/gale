# NixOS: gale as `services.gale.user`'s systemd user service, started at
# boot through lingering (ADR 0012).
self:
{ config, lib, ... }:
let
  cfg = config.services.gale;
in
{
  imports = [ (import ./options.nix self) ];

  config = lib.mkIf cfg.enable {
    users.users.${cfg.user}.linger = true;

    systemd.user.services.gale = {
      description = "gale: schedules and controls spindrift Runs";
      wantedBy = [ "default.target" ];
      unitConfig.ConditionUser = cfg.user;
      serviceConfig = {
        ExecStart = lib.escapeShellArgs cfg.command;
        Restart = "on-failure";
        # Runs leave gale's session but stay in its cgroup. Stopping or
        # upgrading gale must signal only gale, never its Runs.
        KillMode = "process";
      };
    };
  };
}
