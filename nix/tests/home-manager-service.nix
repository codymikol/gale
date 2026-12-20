# Enabling the home-manager module on Linux starts gale as a systemd user
# unit and the journal shows the login URL (US-1, AC 1 first half).
{
  self,
  home-manager,
  pkgs,
}:
pkgs.testers.runNixOSTest {
  name = "gale-home-manager-service";

  nodes.machine = {
    imports = [ home-manager.nixosModules.home-manager ];

    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
      linger = true;
    };

    home-manager.users.alice = {
      imports = [ self.homeManagerModules.default ];
      home.stateVersion = "25.11";
      services.gale.enable = true;
    };
  };

  testScript = ''
    machine.wait_for_unit("multi-user.target")
    machine.wait_for_unit("home-manager-alice.service")
    machine.wait_for_unit("user@1000.service")

    with subtest("enabling the module starts gale"):
        machine.wait_until_succeeds("systemctl --user -M alice@ is-active gale")

    with subtest("the journal shows the login URL"):
        machine.wait_until_succeeds(
            "journalctl _SYSTEMD_USER_UNIT=gale.service | grep -q 'Log in to gale: http://127.0.0.1:7314/'"
        )

    with subtest("the unit kills only gale"):
        kill_mode = machine.succeed("systemctl --user -M alice@ show -p KillMode --value gale").strip()
        assert kill_mode == "process", kill_mode
  '';
}
