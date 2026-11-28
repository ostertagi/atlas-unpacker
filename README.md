# Atlas Unpacker

Desktop tool (Rust + egui) that splits a sprite-sheet image into individual PNGs using its JSON atlas.

## Run
    cargo run --release                  # then drop the image + .json onto the window
    cargo run --release -- sheet.png     # or pass files; a same-named .json is picked up automatically

Needs Rust 1.88+ (`rustup update`). Windows, macOS and Linux (file dialogs use the XDG portal on Linux).
The included Cargo.lock is tested with Rust 1.85; with a newer Rust you can delete it for newer dependencies.

## Features
- TexturePacker / Phaser / Pixi / Aseprite JSON (hash or array), Phaser multi-atlas, plain name/x/y/w/h lists
- Handles rotated sprites; optional "Restore trimmed padding" (original size)
- Atlas view with outlines, click-to-select, filter, preview
- Export to folder, to ZIP, or a single sprite

## Tests
    cargo test
