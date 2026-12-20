{
  description = "gale: one service that schedules and controls spindrift Runs";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # Only the module tests use home-manager; the module itself doesn't.
    home-manager = {
      url = "github:nix-community/home-manager";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      home-manager,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "gale";
          version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).workspace.package.version;
          # Only the Rust sources, so editing the Nix modules or docs doesn't rebuild gale.
          src = nixpkgs.lib.fileset.toSource {
            root = ./.;
            fileset = nixpkgs.lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./crates
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;
          # nixpkgs links rusqlite's libsqlite3-sys against the system SQLite.
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.sqlite ];
          # The web app's JavaScript tests run under Node (tests/web_js.rs);
          # the Consumer tests clone from a fake forge with git.
          nativeCheckInputs = [
            pkgs.nodejs
            pkgs.git
          ];
          meta.mainProgram = "gale";
        };
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = nixpkgs.lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.default;
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [
            clippy
            git
            nodejs
            rustfmt
            rust-analyzer
          ];
        };
      });

      # One `services.gale` option set behind two modules (R-PKG-1, ADR 0012).
      nixosModules.default = import ./nix/nixos-module.nix self;
      homeManagerModules.default = import ./nix/home-manager-module.nix self;

      checks = forAllSystems (
        pkgs:
        {
          gale = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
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
        }
      );
    };
}
