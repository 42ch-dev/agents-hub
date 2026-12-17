{
  description = "Pinned, credential-free real-binary conformance matrix";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.05";
  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: builtins.listToAttrs (map (system: {
        name = system;
        value = f (import nixpkgs { inherit system; config.allowUnfree = false; });
      }) systems);
    in {
      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          name = "agents-hub-real-conformance";
          packages = with pkgs; [
            bash jq nodejs_22 cargo rustc pkg-config openssl
            coreutils gnugrep findutils curl gnutar gzip xz
          ];
          shellHook = ''
            export REAL_BINARY_MATRIX=./scripts/real-binary-matrix.json
            export REAL_BINARY_MODE=container
            export npm_config_userconfig=/dev/null
            export npm_config_globalconfig=/dev/null
            export NPM_CONFIG_USERCONFIG=/dev/null
            export NPM_CONFIG_GLOBALCONFIG=/dev/null
            # Child environments are rebuilt with env -i and private HOME by
            # the runner; no host npmrc, SSH agent or provider key is mounted.
            unset SSH_AUTH_SOCK
            printf '%s\n' 'Run: bash scripts/real-binary-matrix.sh --mode container --matrix scripts/real-binary-matrix.json --output <file>'
          '';
        };
      });
    };
}
