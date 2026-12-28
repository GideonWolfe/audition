# Audition

A minimal, native GTK 4 sample browser for electronic music production.

## Current features

- Add sample folders through the native folder picker; sources survive restarts.
- Discover audio files recursively on a background worker.
- Browse an expandable folder tree, or select **All samples** for the full library.
- Selecting a folder includes samples in its subfolders.
- Sort the central list by sample name, format, folder, or file size using column headers.
- Fuzzy-filter sample names and paths from the search bar, within the current folder.
- Audition the selected sample with **Space**, or use **Shift+Space** to keep its selection.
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

## Theme configuration

GTK's existing theme remains the default. The optional `theme` object in the
saved configuration provides an app accent:

```json
{
  "theme": {
    "accent_color": null
  }
}
```

Add this object alongside the existing `roots`; keep your configured folders.
Set `accent_color` to `"#7c3aed"` for an opaque accent or `"#7c3aed80"` for
about 50% opacity. Both `#RRGGBB` and `#RRGGBBAA` are supported; the last two
digits are opacity (`00` transparent, `ff` opaque), not a leading alpha channel.
The accent customizes search-match text, selected sample rows, the
playing-sample status, and the shared visualizer accent. Missing theme settings
or `null` inherit GTK without installing an accent override. Other widgets,
fonts, backgrounds, and light/dark appearance continue to come from GTK.

Opaque selected backgrounds use contrasting black or white text. Translucent
selection tints keep GTK's normal foreground, and selected search matches
remain fully readable rather than fading with the accent. Nonselected matches
use the configured alpha; `00` makes the colored match text invisible.
Styling is scoped to the app window, not the desktop or other windows. After editing the configuration,
use **Rescan** to reload it; invalid colors are reported without overwriting
settings or replacing the last valid theme. There is no theme editor UI yet.

See [config.schema.json](config.schema.json) for the JSON schema and
[config.example.json](config.example.json) for a default example. The example
has no sample roots; do not replace your existing configuration wholesale.
[src/theme.rs](src/theme.rs) exposes the same resolved accent color for future
waveform and spectrum visualizers, falling back to GTK when unset.

## Fuzzy search

The search bar filters as you type, with a short delay to avoid rescanning the
list on every keystroke. Matching is case-insensitive and allows gaps: `kck`
finds `Kick.wav`. Folder names and extensions are searchable too. Each word
must match within a filename or folder name, not across unrelated directories.
Multiple words must all match, in any order: `drms kck` narrows the list to
matching kicks under a matching drums folder. A word containing `/` can match
across a path boundary. Empty or whitespace-only queries show all samples
within the selected folder. Punctuation is not regex or search-operator syntax.

- **Ctrl+F:** focus the search bar and select the current query.
- **Enter** in the search bar: focus the selected result, or the first result
  when nothing is selected. This does not start playback.
- **Escape** in the search bar, or its clear icon: clear the query without
  changing folders. Space in the search bar types text, not a playback command.

During search, the strongest filename matches come first; folder-only matches
rank lower, and the chosen column sort breaks score ties. Matching characters
in names and folders are bold and underlined, including on already-visible
rows when the query changes. Clearing restores the column sort and removes
highlighting. Playback follows the displayed result order. Editing the query
cancels deferred playback advancement without interrupting the current sound.
The query survives folder changes and rescans but is not saved between launches.

## Keyboard auditioning

Select a sample and keep focus in the sample list:

- **Space:** play the clip, then select the next visible row when it finishes.
  Press Space again before it finishes to stop it and immediately select and
  play the next visible clip.
- **Shift+Space:** play the clip without advancing selection. Shift is checked
  when Space is pressed; it does not need to stay held for the whole clip.
  During playback, Shift+Space restarts the selected clip rather than skipping.
- **Escape:** stop playback without advancing.

Finishing a clip selects the next one but does **not** autoplay it. Only a fresh
Space press during playback skips ahead and starts the next clip. The current
folder filter and column sort determine the order; pressing Space during the
last clip stops it and keeps the final row selected instead of wrapping.
Manually changing selection or folders cancels deferred advance, and Space
plays a newly selected clip rather than skipping over it. Decoding/output errors
leave selection in place. Holding Space does not repeatedly restart or skip
clips. Closing the window stops audio.
The next row is scrolled into view using GTK's native row-navigation API;
keyboard focus follows it only while focus is already in the sample list.

Playback uses GStreamer and the system's default audio output. Files are decoded
on demand; missing files, unavailable output devices, and unsupported/corrupt
audio are reported in the window rather than advancing to another sample.

## Development

Rust (1.85+), GTK 4 (4.12+), and GStreamer (1.20+) are required. The checked-in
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
It also sends Space/Shift+Space through the actual GTK key handler and decodes
short WAVs into a silent sink, checking completion-driven selection, immediate
skipping, sorting, filtering, repeats/restarts, errors, and window-close cleanup
without playing sound through speakers.
The GUI test runs in a subprocess with private XDG config/data/cache directories
set before GTK starts, so it never loads the user's recent-file history.

## Incremental plan

Each slice should remain runnable and receive its own commit.

1. **Application foundation:** Rust/GTK shell, development environment, GUI smoke test.
2. **Folder browsing:** add sample roots, recursive discovery, directory tree, sortable list.
3. **Search:** fuzzy matching across names and paths.
4. **Labels:** persistent, editable tags and tag filtering/sorting.
5. **Auditioning:** quick playback from the list and keyboard controls.
6. **Visualization:** waveform and frequency spectrum during playback.

The foundation, folder browsing, fuzzy search, and keyboard auditioning are implemented.
Editable labels and visualization remain separate slices.
The audio backend is independent of the interface; its decoding tests use a
silent sink and do not need speakers or an audio server.
No web frontend or database is needed at this stage.

## Layout

- [src/catalog.rs](src/catalog.rs): filesystem discovery and directory hierarchy.
- [src/config.rs](src/config.rs): source-folder validation and atomic settings writes.
- [src/theme.rs](src/theme.rs): scoped accent styling and native GTK color fallback.
- [src/playback.rs](src/playback.rs): asynchronous GStreamer playback and decoding tests.
- [src/search.rs](src/search.rs): reusable, case-insensitive fuzzy matching and unit tests.
- [src/views.rs](src/views.rs): virtualized GTK folder tree and sortable sample table.
- [src/ui.rs](src/ui.rs): window, source actions, background tasks, and GUI integration test.