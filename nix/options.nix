# The one `services.gale` option set both modules share (R-PKG-1, ADR 0012),
# and the command line it turns into (R-PKG-2 bootstrap flags).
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
  options.services.gale = {
    enable = lib.mkEnableOption "gale, which schedules and controls spindrift Runs, as a user service";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "gale.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The gale package to run.";
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 7314;
      description = "The loopback port gale serves its web app and API on (`--port`).";
    };

    dataDir = lib.mkOption {
      type = lib.types.nullOr lib.types.str;
      default = null;
      example = "/home/alice/.gale";
      description = ''
        Where gale keeps its database, token, Clones and Runs (`--data-dir`).
        `null` uses gale's default, `~/.gale` of {option}`services.gale.user`.
      '';
    };

    logLevel = lib.mkOption {
      type = lib.types.str;
      default = "info";
      example = "gale=debug,info";
      description = "A tracing filter for gale's logs (`--log-level`).";
    };

    user = lib.mkOption {
      type = lib.types.str;
      description = ''
        The user gale runs as. gale runs in that user's service manager, and
        its data dir, Secrets and container runtime all belong to that user.
      '';
    };

    # The command line, for the modules to put in their unit or agent.
    command = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      internal = true;
      readOnly = true;
      default = [
        (lib.getExe cfg.package)
        "--port"
        (toString cfg.port)
        "--log-level"
        cfg.logLevel
      ]
      ++ lib.optionals (cfg.dataDir != null) [
        "--data-dir"
        cfg.dataDir
      ];
    };
  };
}
