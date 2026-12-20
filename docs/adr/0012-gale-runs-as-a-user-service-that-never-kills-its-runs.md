# gale runs as a user service that never kills its Runs

gale always runs as the Operator's own user, in that user's service manager. Its `~/.gale`, its Secrets and the container runtime its Runs use all belong to that user. The flake ships `packages.default` and one `services.gale` option set (`package`, `port`, `dataDir`, `logLevel`, `user`) behind two modules:

- **home-manager:** a systemd user unit on Linux, a launchd agent on macOS.
- **NixOS:** `systemd.user.services.gale` with `ConditionUser = cfg.user`, plus `users.users.${cfg.user}.linger = true`, so gale starts at boot without a login session. Pointing `user` at a user the module creates gives a dedicated `gale` user, set up the same way.

Runs started with `setsid` (ADR 0006) leave gale's session but stay in its cgroup. systemd's default `KillMode=control-group` would kill every Run when gale stops or restarts. So the unit sets **`KillMode=process`**, and the launchd agent sets **`AbandonProcessGroup=true`**. Stopping gale signals only gale. Its Runs carry on, and the next start adopts them through their files.

## Considered Options

- **A NixOS system service with `User=`.** Rejected: there is no user D-Bus, no delegated cgroup and no `XDG_RUNTIME_DIR`, so rootless podman warns and may not apply memory limits. Run Footprints depend on those limits.
- **Launch each Run in its own scope (`systemd-run --user --scope`).** Rejected: it gives Linux a second launch path that macOS lacks. `KillMode=process` gets the same survival with no change at launch.
- **Accept that restarting the service kills Runs.** Rejected: an upgrade would interrupt every Run, which undoes ADR 0006.
- **A home-manager module only.** Rejected: NixOS hosts without home-manager could not run gale declaratively.

## Consequences

- Runs count against the gale unit's cgroup, including its memory accounting. systemd logs leftover processes when the unit stops. Both are expected.
- An Operator who writes the unit by hand must also set `KillMode=process`. The docs say so.
- With a dedicated `gale` user, `gh auth token` has no login behind it, so the gale credential prefilled on first start (ADR 0010) fails its test, and the Operator enters one.
- Upgrading means replacing the binary and restarting the unit. Running Runs are never touched.
