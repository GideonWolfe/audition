{
  description = "Audition GTK sample browser development environment";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

  outputs = { nixpkgs, ... }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forEachSystem = nixpkgs.lib.genAttrs systems;
    in
    {
      devShells = forEachSystem (system:
        let
          pkgs = import nixpkgs { inherit system; };
          schemaDataDirs = pkgs.lib.concatMapStringsSep ":"
            (package: "${package}/share/gsettings-schemas/${package.name}")
            [ pkgs.gtk4 pkgs.gsettings-desktop-schemas ];
        in
        {
          default = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              pkg-config
              xvfb-run
            ];

            buildInputs = [ pkgs.gtk4 pkgs.gsettings-desktop-schemas ];

            shellHook = ''
              export XDG_DATA_DIRS="${schemaDataDirs}:${pkgs.lib.makeSearchPath "share" [ pkgs.gtk4 pkgs.hicolor-icon-theme pkgs.adwaita-icon-theme ]}:''${XDG_DATA_DIRS:-}"
            '';
          };
        });
    };
}
