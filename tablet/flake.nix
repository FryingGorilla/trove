# Tools to build the tablet's system and put it there. Separate from the
# server's flake: `nix develop path:./tablet` (from the project), see README.md.
{
  description = "Trove's system for a tablet";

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
      android = (pkgs.androidenv.composeAndroidPackages {
        platformVersions = [ "36" ];
        buildToolsVersions = [ "36.0.0" ];
        includeEmulator = false;
        includeSystemImages = false;
      }).androidsdk;
      tools = with pkgs; [
        android jdk21 zip go curl # the app
        e2fsprogs python3 imagemagick xz # the image
        android-tools # the tablet
      ];
      shell = more: pkgs.mkShell {
        packages = tools ++ more;
        ANDROID_HOME = "${android}/libexec/android-sdk";
        JAVA_HOME = pkgs.jdk21.home;
        shellHook = ''export PATH="$PATH:$ANDROID_HOME/build-tools/36.0.0"'';
      };
    in {
      devShells.x86_64-linux = {
        default = shell [ ];
        # For a tablet that fastboot does not unlock.
        unlock = shell [ pkgs.mtkclient ];
      };
    };
}
