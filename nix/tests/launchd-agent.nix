# On macOS the home-manager module makes a launchd agent that abandons its
# process group, so stopping gale never kills a Run (ADR 0012). Darwin can't
# be built here, so this evaluates a Darwin home and checks the agent's plist.
{
  self,
  home-manager,
  nixpkgs,
  pkgs,
}:
let
  home = home-manager.lib.homeManagerConfiguration {
    pkgs = nixpkgs.legacyPackages.aarch64-darwin;
    modules = [
      self.homeManagerModules.default
      {
        home.username = "alice";
        home.homeDirectory = "/Users/alice";
        home.stateVersion = "25.11";
        services.gale = {
          enable = true;
          port = 7400;
        };
      }
    ];
  };
  agents = home.config.launchd.agents;
  plist = builtins.unsafeDiscardStringContext (
    pkgs.lib.generators.toPlist { escape = true; } agents.gale.config
  );
in
pkgs.runCommand "gale-launchd-agent"
  {
    inherit plist;
    passAsFile = [ "plist" ];
  }
  ''
    ${pkgs.lib.optionalString (
      home.config.systemd.user.services ? gale
    ) "exit 1 # a systemd unit on Darwin"}
    test ${pkgs.lib.boolToString agents.gale.enable} = true
    tr -d ' \t\n' < "$plistPath" > plist
    grep -q '<key>AbandonProcessGroup</key><true/>' plist
    grep -q '<key>RunAtLoad</key><true/>' plist
    grep -q '/bin/gale</string><string>--port</string><string>7400</string>' plist
    touch $out
  ''
