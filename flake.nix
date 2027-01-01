{
  description = "Trove: a small personal server";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.11";
  # Prebuilt Rust with the ARM standard library. Plain nixpkgs would compile
  # the whole compiler to get one.
  inputs.rust-overlay.url = "github:oxalica/rust-overlay";
  inputs.rust-overlay.inputs.nixpkgs.follows = "nixpkgs";

  inputs.crane.url = "github:ipetkov/crane";

  outputs = { self, nixpkgs, rust-overlay, crane }:
    let
      forAll = f: nixpkgs.lib.genAttrs [ "x86_64-linux" "aarch64-linux" ] (system:
        f (nixpkgs.legacyPackages.${system}.extend rust-overlay.overlays.default));
      arm = "aarch64-unknown-linux-musl";
      toolchain = pkgs: pkgs.rust-bin.stable.latest.minimal.override {
        extensions = [ "clippy" "rustfmt" ];
        targets = [ arm ];
      };
      # The C compiler and linker for a static ARM binary, from any machine.
      armEnv = pkgs:
        let
          cc = pkgs.pkgsCross.aarch64-multiplatform.pkgsStatic.stdenv.cc;
          tool = name: "${cc}/bin/${cc.targetPrefix}${name}";
        in {
          CC_aarch64_unknown_linux_musl = tool "cc";
          AR_aarch64_unknown_linux_musl = tool "ar";
          CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER = tool "cc";
        };
    in {
      nixosModules.agent = import ./deploy/agent.nix self;

      devShells = forAll (pkgs: {
        default = pkgs.mkShell ({ packages = [ (toolchain pkgs) pkgs.nodejs ]; } // armEnv pkgs);
      });

      packages = forAll (pkgs:
        let
          inherit (pkgs) lib;
          web = pkgs.buildNpmPackage {
            pname = "trove-web";
            version = "0.1.0";
            src = lib.fileset.toSource {
              root = ./web;
              fileset = lib.fileset.unions [
                ./web/package.json ./web/package-lock.json ./web/index.html
                ./web/vite.config.js ./web/svelte.config.js ./web/src ./web/public
              ];
            };
            npmDepsHash = "sha256-RTg3tGYnZq7zxq5uQeMVKb8RCQKCQG0TUKV6Oqc0Jxs=";
            installPhase = "cp -r dist $out";
          };

          # Crane builds the libraries in a derivation of their own, so editing
          # our code does not recompile them.
          craneLib = (crane.mkLib pkgs).overrideToolchain toolchain;
          # One binary with the interface inside, built for `target`.
          trove = target: extra:
            let
              common = {
                src = lib.fileset.toSource {
                  root = ./.;
                  fileset = lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./src ];
                };
                strictDeps = true;
                CARGO_BUILD_TARGET = target;
              } // extra;
            in craneLib.buildPackage (common // {
              cargoArtifacts = craneLib.buildDepsOnly common;
              postPatch = "mkdir web && cp -r ${web} web/dist";
            });

        in {
          default = trove pkgs.stdenv.hostPlatform.rust.rustcTarget { };
          # A static binary for an ARM server, from any machine.
          arm64 = trove arm (armEnv pkgs // { doCheck = false; });
        });
    };
}
