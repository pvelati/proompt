{
  description = "Proompt: generate and optimize prompts for Qwen4-35B-A3B with a local OpenAI-compatible model";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.11";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      src = nixpkgs.lib.cleanSourceWith {
        src = ./.;
        filter =
          path: type:
          let
            base = baseNameOf path;
          in
          !(builtins.elem base [
            "target"
            "result"
            ".git"
          ]);
      };
      mkPackage =
        pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "proompt";
          version = "0.1.0";
          inherit src;
          cargoLock.lockFile = ./Cargo.lock;
          meta = {
            description = "Prompt generator and optimizer CLI for local Qwen4-35B-A3B";
            mainProgram = "proompt";
            license = pkgs.lib.licenses.asl20;
          };
        };
    in
    {
      packages = forAllSystems (pkgs: rec {
        proompt = mkPackage pkgs;
        default = proompt;
      });

      checks = forAllSystems (
        pkgs:
        let
          pkg = mkPackage pkgs;
        in
        {
          package = pkg;
          clippy = pkg.overrideAttrs (old: {
            pname = "proompt-clippy";
            nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy ];
            buildPhase = ''
              runHook preBuild
              cargo clippy --all-targets --offline -- -D warnings
              runHook postBuild
            '';
            doCheck = false;
            installPhase = "touch $out";
          });
          fmt = pkgs.runCommand "proompt-fmt" { nativeBuildInputs = [ pkgs.cargo pkgs.rustfmt ]; } ''
            cd ${src}
            cargo fmt --all -- --check
            touch $out
          '';
        }
      );

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.cargo
            pkgs.rustc
            pkgs.rustfmt
            pkgs.clippy
            pkgs.cargo-audit
            pkgs.gitleaks
            pkgs.mdbook
          ];
          RUST_SRC_PATH = "${pkgs.rustPlatform.rustLibSrc}";
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt-rfc-style);
    };
}
