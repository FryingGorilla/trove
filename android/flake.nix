# Tools to build and try the Android app. Separate from the server's flake:
# `nix develop path:./android` (from the project), then see README.md here.
{
  description = "Trove for Android";

  # The same nixpkgs as the server.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/6aa7b2cef3e53e8098d6f01a7dc8f54b350f4957";

  outputs = { nixpkgs, ... }:
    let
      pkgs = import nixpkgs {
        system = "x86_64-linux";
        config = {
          allowUnfree = true;
          # The Android SDK's licence, which building any Android app needs.
          android_sdk.accept_license = true;
        };
      };
      sdk = emulator: pkgs.androidenv.composeAndroidPackages ({
        platformVersions = [ "36" ] ++ pkgs.lib.optional emulator "35";
        buildToolsVersions = [ "36.0.0" ];
        includeEmulator = emulator;
        includeSystemImages = emulator;
      } // pkgs.lib.optionalAttrs emulator {
        systemImageTypes = [ "default" ];
        abiVersions = [ "x86_64" ];
      });
      shell = emulator:
        let android = (sdk emulator).androidsdk;
        in pkgs.mkShell {
          packages = [ android pkgs.jdk21 pkgs.zip ];
          ANDROID_HOME = "${android}/libexec/android-sdk";
          JAVA_HOME = pkgs.jdk21.home;
        };
    in {
      devShells.x86_64-linux = {
        default = shell false;
        emulator = shell true;
      };
    };
}
