# Audition

A minimal, native GTK 4 sample browser for electronic music production.

## Development

Rust (1.85+) and GTK 4 (4.10+) are required. The checked-in Nix flake provides
the compiler, GTK libraries, and headless GUI test tools on Linux without
changing system packages.

```sh
nix develop
cargo run
```

On other Linux distributions, install Rust, `pkg-config`, and the GTK 4
development package through the usual package manager, then run `cargo run`.

## Checks

Run these inside the development shell:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
GTK_A11Y=none GSK_RENDERER=cairo xvfb-run -a cargo test -- --include-ignored --test-threads=1
```

The GUI smoke test is ignored by default so ordinary tests do not require a
display. The final command constructs and presents the window under a virtual
X server.

## Incremental plan

Each slice should remain runnable and receive its own commit.

1. **Application foundation:** Rust/GTK shell, development environment, GUI smoke test.
2. **Folder browsing:** add sample roots, recursive discovery, directory tree, sortable list.
3. **Search:** fuzzy matching across names and paths.
4. **Labels:** persistent, editable tags and tag filtering/sorting.
5. **Auditioning:** quick playback from the list and keyboard controls.
6. **Visualization:** waveform and frequency spectrum during playback.

The first slice is deliberately a shell; it does not claim to index or play
audio yet. No web frontend, database, or audio engine is needed at this stage.