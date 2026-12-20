# home-manager: gale as a systemd user unit on Linux, a launchd agent on
# macOS (ADR 0012).
self:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.gale;
in
{
  imports = [ (import ./options.nix self) ];

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
      {
        # home-manager manages one user's home; gale runs as that user.
        services.gale.user = lib.mkDefault config.home.username;
        assertions = [
          {
            assertion = cfg.user == config.home.username;
            message = "services.gale.user must be the home-manager user, ${config.home.username}.";
          }
        ];
      }

      (lib.mkIf pkgs.stdenv.hostPlatform.isLinux {
        systemd.user.services.gale = {
          Unit.Description = "gale: schedules and controls spindrift Runs";
          Service = {
            ExecStart = lib.escapeShellArgs cfg.command;
            Restart = "on-failure";
            # Runs leave gale's session but stay in its cgroup. Stopping or
            # upgrading gale must signal only gale, never its Runs.
            KillMode = "process";
          };
          Install.WantedBy = [ "default.target" ];
        };
      })

      (lib.mkIf pkgs.stdenv.hostPlatform.isDarwin {
        launchd.agents.gale = {
          enable = true;
          config = {
            ProgramArguments = cfg.command;
            RunAtLoad = true;
            KeepAlive.SuccessfulExit = false;
            # Stopping or upgrading gale must not kill its Runs.
            AbandonProcessGroup = true;
            StandardOutPath = "${config.home.homeDirectory}/Library/Logs/gale.log";
            StandardErrorPath = "${config.home.homeDirectory}/Library/Logs/gale.log";
          };
        };
      })
    ]
  );
}
