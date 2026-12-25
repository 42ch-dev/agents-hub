{
  description = "Pinned, credential-free real-binary conformance matrix";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-25.05";
  inputs.fenix.url = "github:nix-community/fenix";
  inputs.fenix.inputs.nixpkgs.follows = "nixpkgs";
  outputs = { self, nixpkgs, fenix }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = f: builtins.listToAttrs (map (system: {
        name = system;
        value = f (import nixpkgs { inherit system; config.allowUnfree = false; }) system;
      }) systems);
    in {
      devShells = forAllSystems (pkgs: system: {
        default = pkgs.mkShell {
          name = "agents-hub-real-conformance";
          packages = (with pkgs; [
            bash jq nodejs_24 pkg-config openssl
            coreutils gnugrep findutils curl gnutar gzip xz
          ]) ++ [
            (fenix.packages.${system}.toolchainOf {
              channel = "1.97.0";
              sha256 = "3804d2666f7c12ce64205baa69b6be52f910b45b158091013264beb7aa1de7f5";
            }).minimalToolchain
          ];
          shellHook = ''
            export npm_config_userconfig=/dev/null
            export npm_config_globalconfig=/dev/null
            export NPM_CONFIG_USERCONFIG=/dev/null
            export NPM_CONFIG_GLOBALCONFIG=/dev/null
            # Fixed Rust/Node development shell for the real-binary matrix.
            # It does not preinstall the 26 harness CLIs: the runner discovers
            # harness binaries already present on the host or Nix profile and
            # symlinks them into its private HOME. Child environments are
            # rebuilt with env -i and private HOME; no host npmrc, SSH agent or
            # provider key is mounted.
            unset SSH_AUTH_SOCK
            printf '%s\n' 'Run: bash scripts/real-binary-matrix.sh --mode container --matrix scripts/real-binary-matrix.json --output <file>'
            printf '%s\n' 'Container mode uses harness binaries available on the host/Nix profile; it does not provision them.'
          '';
        };
      });
    };
}
