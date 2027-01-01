The terminal's fonts, fetched only when a terminal is opened.

`mono-regular.woff2` and `mono-bold.woff2` are [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono)
(SIL Open Font License 1.1) cut down to what a terminal shows, renamed Trove Mono,
with arrows and blocks that fill the line and the dots of spinners and graphs
added. To make them again:

    jetbrains=$(nix build --inputs-from . nixpkgs#jetbrains-mono --no-link --print-out-paths)
    icons=$(nix build --inputs-from . nixpkgs#nerd-fonts.symbols-only --no-link --print-out-paths)
    nix shell --impure --expr 'with (builtins.getFlake (toString ./.)).inputs.nixpkgs.legacyPackages.${builtins.currentSystem}; python3.withPackages (p: [ p.fonttools p.brotli ])' \
      -c python3 web/src/fonts/make.py $jetbrains/share/fonts/truetype \
      $(find $icons -name SymbolsNerdFontMono-Regular.ttf)

`symbols.woff2` is Symbols Nerd Font Mono from
<https://github.com/ryanoasis/nerd-fonts> (MIT; each icon set in it keeps its own
licence, listed there), renamed Trove Symbols, with each icon as wide as one letter
of the font above. It has the icons in shell prompts.
