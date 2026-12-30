{
  description = "gale: one service that schedules and controls spindrift Runs";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    # Only the module tests use home-manager; the module itself doesn't.
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # gale is its own Consumer: it works its own issues.
    spindrift.url = "github:jordansmall/spindrift";
  };

  outputs =
    inputs@{
      self,
      nixpkgs,
      flake-parts,
      home-manager,
      spindrift,
    }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];

      # Makes this flake a spindrift Consumer. It claims apps.default for the
      # spindrift CLI, which gale's Prepare and launch run as `nix run <clone>#`,
      # so gale's own binary is apps.gale.
      imports = [ spindrift.flakeModules.default ];

      flake = {
        # One `services.gale` option set behind two modules (R-PKG-1, ADR 0012).
        nixosModules.default = import ./nix/nixos-module.nix self;
        homeManagerModules.default = import ./nix/home-manager-module.nix self;
      };

      perSystem =
        { config, pkgs, ... }:
        let
          gale = pkgs.rustPlatform.buildRustPackage {
            pname = "gale";
            version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
            # Only the Rust sources and LICENSE, so editing the Nix modules or docs doesn't rebuild gale.
            src = nixpkgs.lib.fileset.toSource {
              root = ./.;
              fileset = nixpkgs.lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./LICENSE
                ./crates
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            # nixpkgs links rusqlite's libsqlite3-sys against the system SQLite.
            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = [ pkgs.sqlite ];
            # The web app's JavaScript tests run under Node (tests/web_js.rs);
            # the Consumer tests clone from a fake git host with git.
            nativeCheckInputs = [
              pkgs.nodejs
              pkgs.git
            ];
            postInstall = ''
              install -Dm644 LICENSE $out/share/licenses/gale/LICENSE
            '';
            meta = {
              mainProgram = "gale";
              # ofl covers the web fonts embedded in the binary.
              license = with pkgs.lib.licenses; [ mit ofl ];
            };
          };
        in
        {
          spindrift = {
            # The default 5g is too small for an agent's full `cargo test` or
            # clippy build of the workspace: it OOM-killed the orchestrator
            # mid-run.
            infra.limits.memory = "15g";

            # `p` is the Box image's Linux nixpkgs: what an agent needs to
            # build, test and lint gale.
            infra.image = {
              packages = p: [
                p.cargo
                p.rustc
                p.clippy
                p.rustfmt
                p.gcc
                p.pkg-config
                p.sqlite
                p.nodejs
                p.git
              ];
              prefetch = "cargo fetch || true";
            };

            forge = {
              backend = "github";
              repoSlug = "codymikol/gale";
            };

            git.user = {
              name = "bot";
              email = "hi@codymikol.com";
            };

            agents.drivers.claude.models = {
              default = "claude-sonnet-5-6";
              # Deprecated per-agent knobs, kept in step so the input document
              # never carries a stale 5.5 REVIEW_MODEL/WORKER_MODEL.
              review = "claude-opus-5-6";
              worker = "claude-sonnet-5-6";
              byName = {
                worker.model = "claude-sonnet-5-6";
                reviewer.model = "claude-opus-5-6";
                review-axis.model = "claude-opus-5-6";
              };
            };
          };

          packages.default = gale;

          apps.gale = {
            type = "app";
            program = nixpkgs.lib.getExe gale;
          };

          devShells.default = pkgs.mkShell {
            inputsFrom = [ gale ];
            packages = with pkgs; [
              clippy
              git
              nodejs
              rustfmt
              rust-analyzer
              config.packages.spindrift
            ];
          };

          checks = {
            inherit gale;
          }
          // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            nixos-service = import ./nix/tests/nixos-service.nix { inherit self pkgs; };
            home-manager-service = import ./nix/tests/home-manager-service.nix {
              inherit self home-manager pkgs;
            };
            launchd-agent = import ./nix/tests/launchd-agent.nix {
              inherit
                self
                home-manager
                nixpkgs
                pkgs
                ;
            };
          };
        };
    };
}
