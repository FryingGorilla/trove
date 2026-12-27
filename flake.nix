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
    in {
      devShells = forAll (pkgs: {
        default = pkgs.mkShell { packages = [ (toolchain pkgs) pkgs.nodejs ]; };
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
            npmDepsHash = "sha256-YZork5svZL7am0ZBwuufYDHq/Nd/PncdvYwbZ9qLpqc=";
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

          # A static binary for an ARM server, from any machine.
          cc = pkgs.pkgsCross.aarch64-multiplatform.pkgsStatic.stdenv.cc;
          linker = "${cc}/bin/${cc.targetPrefix}cc";
        in {
          default = trove pkgs.stdenv.hostPlatform.rust.rustcTarget { };
          arm64 = trove arm {
            doCheck = false;
            CC_aarch64_unknown_linux_musl = linker;
            AR_aarch64_unknown_linux_musl = "${cc}/bin/${cc.targetPrefix}ar";
            CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER = linker;
          };
        });
    };
}
