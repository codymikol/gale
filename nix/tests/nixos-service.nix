# The NixOS module runs gale as alice's user service (R-PKG-1, ADR 0012):
# it starts at boot through lingering, only for alice, prints the login URL
# to the journal, and restarting it leaves a detached child of gale alive.
{ self, pkgs }:
let
  gale = self.packages.${pkgs.stdenv.hostPlatform.system}.default;

  # gale, but it first forks a detached child the way gale launches a Run
  # (setsid, ADR 0006), then execs gale in its place, so the child's parent
  # is gale's main process.
  galeWithRun = pkgs.writeShellScriptBin "gale" ''
    ${pkgs.util-linux}/bin/setsid ${pkgs.bash}/bin/sh -c \
      'echo $$ > "$HOME/run.pid"; exec ${pkgs.coreutils}/bin/sleep infinity' &
    exec ${pkgs.lib.getExe gale} "$@"
  '';
in
pkgs.testers.runNixOSTest {
  name = "gale-nixos-service";

  nodes.machine = {
    imports = [ self.nixosModules.default ];

    users.users.alice = {
      isNormalUser = true;
      uid = 1000;
    };
    users.users.bob = {
      isNormalUser = true;
      uid = 1001;
    };

    services.gale = {
      enable = true;
      user = "alice";
      package = galeWithRun;
      port = 7400;
      logLevel = "debug";
    };
  };

  testScript = ''
    def alice(cmd):
        return machine.succeed(f"systemctl --user -M alice@ {cmd}").strip()

    machine.wait_for_unit("multi-user.target")

    with subtest("lingering starts alice's manager, and gale with it, at boot"):
        machine.succeed("test -e /var/lib/systemd/linger/alice")
        machine.wait_for_unit("user@1000.service")
        machine.wait_until_succeeds("systemctl --user -M alice@ is-active gale")

    with subtest("the journal shows the login URL"):
        machine.wait_until_succeeds(
            "journalctl _SYSTEMD_USER_UNIT=gale.service | grep -q 'Log in to gale: http://127.0.0.1:7400/'"
        )

    with subtest("the unit kills only gale, runs only for alice, and passes the options"):
        unit = machine.succeed("cat /etc/systemd/user/gale.service")
        assert "KillMode=process" in unit, unit
        assert "ConditionUser=alice" in unit, unit
        assert "--port 7400" in unit, unit
        assert "--log-level debug" in unit, unit
        assert alice("show -p KillMode --value gale") == "process"

    with subtest("gale does not start for other users"):
        machine.succeed("systemctl start user@1001.service")
        machine.wait_for_unit("user@1001.service")
        result = machine.succeed("systemctl --user -M bob@ show -p ConditionResult --value gale").strip()
        assert result == "no", result
        machine.fail("systemctl --user -M bob@ is-active gale")

    with subtest("restarting gale leaves its detached child alive"):
        machine.wait_for_file("/home/alice/run.pid")
        child = machine.succeed("cat /home/alice/run.pid").strip()
        old_main = alice("show -p MainPID --value gale")
        parent = machine.succeed(f"ps -o ppid= -p {child}").strip()
        assert parent == old_main, f"child {child} has parent {parent}, gale is {old_main}"

        alice("restart gale")
        machine.wait_until_succeeds("systemctl --user -M alice@ is-active gale")
        new_main = alice("show -p MainPID --value gale")
        assert new_main != old_main, "gale did not restart"
        machine.succeed(f"kill -0 {child}")
  '';
}
