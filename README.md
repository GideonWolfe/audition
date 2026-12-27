# Audition

A minimal, native GTK 4 sample browser for electronic music production.

## Current features

- Add sample folders through the native folder picker; sources survive restarts.
- Discover audio files recursively on a background worker.
- Browse an expandable folder tree, or select **All samples** for the full library.
- Selecting a folder includes samples in its subfolders.
- Sort the central list by sample name, format, folder, or file size using column headers.
- Rescan after changing files on disk; selection is preserved when possible.
- Remove a source from the library without deleting any files.

WAV/WAVE, AIF/AIFF, FLAC, Ogg, Opus, MP3, M4A/AAC, and CAF files are discovered by
extension (case-insensitively). Discovery does not yet decode or validate audio.
Hidden folders are included; symbolic links are skipped to prevent loops or
scanning outside a source. Overlapping sources do not duplicate samples in the
list. Unreadable locations produce a warning without discarding readable files.

Sources are stored as JSON in Audition's XDG configuration directory. Malformed
settings are reported rather than silently overwritten; fix the file and use
**Rescan** to retry. The sample catalog is rebuilt from disk on startup, not
stored in a database. There is no automatic filesystem watcher yet.

## Development

Rust (1.85+), GTK 4 (4.10+), and GStreamer (1.20+) are required. The checked-in
Nix flake provides the compiler, GTK libraries, GStreamer decoding/output
plugins, and headless GUI test tools on Linux without changing system packages.

```sh
nix develop
cargo run
```

On other Linux distributions, install Rust, `pkg-config`, the GTK 4 and
GStreamer development packages, and GStreamer's Base, Good, and libav plugins
through the usual package manager, then run `cargo run`.

### File-picker runtime settings

GTK's folder picker needs the `org.gtk.gtk4.Settings.FileChooser` GSettings
schema. Nix stores this separately from GTK's normal data directory; the
development shell exposes the GTK and desktop schemas through `XDG_DATA_DIRS`.
After updating the shell, exit an already-open development shell and enter
`nix develop` again (or use `nix develop -c cargo run`).

If the schema is unavailable, **Add folder** now reports an error instead of
allowing GTK to abort. No desktop-portal configuration changes are needed for
this fix.

## Checks

Run these inside the development shell:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
GTK_A11Y=none GDK_BACKEND=x11 GDK_DEBUG=no-portals GSK_RENDERER=cairo GSETTINGS_BACKEND=memory xvfb-run -a cargo test -- --include-ignored --test-threads=1
```

The GUI smoke test is ignored by default so ordinary tests do not require a
display. The final command opens and cancels the actual GTK picker, checks its
missing-schema guard, and exercises background scanning, folder filtering,
sorting, rescanning, and source persistence under a virtual X server. Portals
are disabled for this test to exercise GTK's native fallback regardless of
desktop configuration. It uses temporary folders and an in-memory settings
backend, never the real library or saved picker preferences.

## Incremental plan

Each slice should remain runnable and receive its own commit.

1. **Application foundation:** Rust/GTK shell, development environment, GUI smoke test.
2. **Folder browsing:** add sample roots, recursive discovery, directory tree, sortable list.
3. **Search:** fuzzy matching across names and paths.
4. **Labels:** persistent, editable tags and tag filtering/sorting.
5. **Auditioning:** quick playback from the list and keyboard controls.
6. **Visualization:** waveform and frequency spectrum during playback.

The foundation and folder-browsing slices are implemented. Fuzzy search,
editable labels, playback, and visualization are deliberately left for separate
commits. No web frontend, database, or audio engine is needed at this stage.

## Layout

- [src/catalog.rs](src/catalog.rs): filesystem discovery and directory hierarchy.
- [src/config.rs](src/config.rs): source-folder validation and atomic settings writes.
- [src/views.rs](src/views.rs): virtualized GTK folder tree and sortable sample table.
- [src/ui.rs](src/ui.rs): window, source actions, background tasks, and GUI integration test.