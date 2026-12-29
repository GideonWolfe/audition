# Audition

A minimal, native GTK 4 sample browser for electronic music production.

## Current features

- Add sample folders through the native folder picker; sources survive restarts.
- Discover audio files recursively on a background worker.
- Browse an expandable folder tree, or select **All samples** for the full library.
- Selecting a folder includes samples in its subfolders.
- Sort the central list by sample name, format, folder, or file size using column headers.
- Show or hide table columns from the **Columns** dropdown; choices survive restarts.
- Fuzzy-filter sample names and paths from the search bar, within the current folder.
- Estimate sample BPM silently in the background, with a persistent local cache.
- Sort by estimated BPM and filter by BPM range or estimated/unknown status.
- Audition the selected sample with **Space**, or use **Shift+Space** to keep its selection.
- View waveforms and spectrograms in a resizable, full-width bottom pane.
- Rescan after changing files on disk; selection is preserved when possible.
- Remove a source from the library without deleting any files.

WAV/WAVE, AIF/AIFF, FLAC, Ogg, Opus, MP3, M4A/AAC, and CAF files are discovered by
extension (case-insensitively). Discovery does not yet decode or validate audio.
Hidden folders are included; symbolic links are skipped to prevent loops or
scanning outside a source. Overlapping sources do not duplicate samples in the
list. Unreadable locations produce a warning without discarding readable files.

Sources are stored as JSON in Audition's XDG configuration directory. Malformed
settings are reported rather than silently overwritten; fix the file and use
**Rescan** to retry. The sample catalog is rebuilt from disk on startup; derived
BPM metadata is cached separately in SQLite. There is no automatic filesystem
watcher yet.

## Table columns

Open **Columns** beside the search bar and check or uncheck **Sample**, **Format**,
**Folder**, **Size**, and **BPM**. Changes apply immediately; the menu stays open
so several columns can be changed at once. All columns start visible. Even if
all are hidden, the menu remains available to restore them.

BPM uses content-based sizing so full tempo values remain readable as analysis
arrives or the system font changes. It can also be resized using its header.
With only BPM visible, values stay near the start of the column rather than
being pushed to the far right.

Visibility is saved with the source settings and survives rescans and restarts.
Hiding a column keeps its width and sorting, without changing the selected
sample, search/BPM filters, analysis, or playback. A failed settings write is
reported and the checkbox reverts. Invalid configuration disables the menu until
the file is fixed and **Rescan** reloads it.

The optional `hidden_columns` setting lists stable keys: `name` (the **Sample**
heading), `format`, `folder`, `size`, and `bpm`. For example,
`"hidden_columns": ["folder", "size"]` hides paths and file sizes. An empty or
missing list shows all columns. Keep existing `roots` and `theme` settings when
editing the configuration manually; use **Rescan** to apply edits.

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
[src/theme.rs](src/theme.rs) exposes the same resolved accent color for
visualizers, falling back to GTK when unset.

## Fuzzy search

The search bar filters as you type, with a short delay to avoid rescanning the
list on every keystroke. Matching is case-insensitive and allows gaps: `kck`
finds `Kick.wav`. Folder names and extensions are searchable too. Each word
must match within a filename or folder name, not across unrelated directories.
Multiple words must all match, in any order: `drms kck` narrows the list to
matching kicks under a matching drums folder. A word containing `/` can match
across a path boundary. Empty or whitespace-only queries show all samples
within the selected folder. Punctuation is not regex or search-operator syntax.

- **/** or **Ctrl+F:** focus the search bar and select the current query.
  While editing text, **/** types a literal slash instead.
- **Tab** or **Enter** in the search bar: select and focus the current result,
  or the first result when nothing is selected. This does not start playback;
  **Space** then auditions that selection. **Shift+Tab** keeps normal backward
  focus navigation.
- **Escape** in the search bar, or its clear icon: clear the query without
  changing folders. Space in the search bar types text, not a playback command.

During search, the strongest filename matches come first; folder-only matches
rank lower, and the chosen column sort breaks score ties. Matching characters
in names and folders are bold and underlined, including on already-visible
rows when the query changes. Clearing restores the column sort and removes
highlighting. Playback follows the displayed result order. Editing the query
cancels deferred playback advancement without interrupting the current sound.
The query survives folder changes and rescans but is not saved between launches.

## BPM analysis and filtering

**Analyze BPM** starts enabled and scans the entire library on a background
worker, without playing audio or blocking browsing and playback. Progress appears
beside the BPM controls. Uncheck it to pause; check it again to resume using
cached results. Startup and **Rescan** restore unchanged cached tags first,
then analyze new or modified files one at a time.

The **BPM** column shows `≈120.2` for an estimate, `…` while pending, and `—`
when analysis is unavailable. Hover for the confidence score or failure reason.
Its header sorts by tempo. Choose **Estimated** or **Unknown**, or set inclusive
minimum/maximum bounds. A bound of **0** means unrestricted; the clear button
resets all BPM filters. Bounds apply to the displayed one-decimal value and
exclude unknown/pending samples. Unknown excludes pending analysis. The BPM,
folder, and text filters intersect. Filters survive rescans but are session-only;
changing them cancels deferred playback advancement without stopping audio.

This starter uses `bpm-finder-tools` 0.1.0 on amplitude data decoded through the
same GStreamer plugins as playback. It examines at most the first **60 seconds**
and searches **70–180 BPM**. The detector requires at least **three seconds**:
short loops and one-shots remain untagged. Silence, decoding failures, and
near-tied candidates also remain unknown. Stereo channel magnitudes are combined
without opposite-phase cancellation. Confidence is a heuristic, not a calibrated
probability. Tempo is approximate, half-/double-time errors are possible, and
non-rhythmic audio can still produce false positives. Manual correction, filename
tempo parsing, and short-loop inference are not implemented yet.

SQLite metadata lives under Audition's XDG data directory, normally
**~/.local/share/audition/analysis.sqlite3**. Entries include the file path, size,
nanosecond modification time, analyzer version/settings, BPM, confidence, and
unavailable reason. File changes invalidate cached tags on the next rescan;
unknown outcomes are cached too so they are not retried on every launch.
Source files are never modified. Removed sources disappear from the list; their
unused cache entries may remain. Database failures are reported beside the BPM
controls without disabling the browser. This is a rebuildable analysis cache,
not yet a general editable-tag database. To force a complete reanalysis, close
Audition and remove its analysis database (and any matching SQLite sidecars).
SQLite is bundled by the Rust dependency; no database server or system SQLite
installation is required.

## Vim navigation

With focus in the sample list or folder tree:

- **j / k:** select the next / previous visible row, without wrapping.
- **h:** move from samples to the folder tree. In the tree, collapse the current
  folder, or select its parent if already collapsed.
- **l:** expand the current folder, or select its first child if already expanded.
  On a leaf folder or **All samples**, move to the sample results.
- **gg:** select the first visible row; press the two lowercase keys within one
  second, without another key or focus change between them.
- **G** (**Shift+g**): select the last visible row.
- **/**: focus search and select the current query; **Tab** or **Enter** returns
  to the results.

Navigation scrolls the selection into view and follows the current filters and
sort order. It never starts playback. Vim shortcuts do not intercept typing in
search or other text fields; ordinary arrow keys and existing shortcuts remain
available.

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

## Visualizers

The **Visualizers** pane sits below both the folder tree and central sample
list, spanning the full window width. Drag the horizontal divider to resize it.
Switch between **Waveform**, **Spectrogram**, and **Spectrum** using the tabs. Switching tabs
does not change selection or playback and retains already-loaded views.

Selecting a sample loads its full waveform on a background worker, without
playing audio. The view combines the minimum and maximum amplitudes of all
channels, preserving transients and opposite-phase stereo signals. Amplitude
is not normalized: quiet clips stay quiet. Time labels show the full duration,
and a moving playhead follows playback when the displayed sample is playing.
Changing selection does not start or stop audio; it cancels any outdated
waveform load. Clearing selection clears the viewer. Corrupt files or missing
decoders show **Waveform unavailable**, with details in its tooltip.

Waveform decoding uses the same GStreamer plugins as playback, with a silent
sink and a bounded-memory peak envelope rather than retaining the decoded
audio. Waveform loading does not block scanning, searching, or keyboard controls.

**Spectrogram** shows frequency content across the full sample: time runs left
to right, and frequency increases bottom to top on a logarithmic scale from
20 Hz (or lower for very low sample rates) to half the sample rate. Frequency
labels show the range and midpoint. The heat map runs from near-black/purple
for quiet content through red/orange to pale yellow for loud content, with a
fixed **−90 to 0 dBFS** scale rather than per-file normalization.

Spectrogram analysis starts on a background worker when its tab is first opened
for a selection. It uses a 2048-point Hann-windowed FFT with 75% overlap,
combining channel magnitudes without cancelling opposite-phase stereo. Long
files use bounded-memory time buckets that preserve brief frequency peaks.
The playback cursor, rescan updates, selection clearing, and cancellation work
in both views. Unsupported or corrupt files show **Spectrogram unavailable**,
with details in its tooltip. No new GStreamer plugins are required.

**Spectrum** is a live frequency analyzer of the actual playing clip, not a
precomputed spectrogram frame. Frequency runs left to right on a logarithmic
scale; level runs bottom to top from **−90 to 0 dBFS**. The current trace uses
the configured accent. Updates follow the playback clock, and separate channel
analysis preserves opposite-phase stereo. Browsing or switching tabs does not
interrupt playback: the analyzer continues following the playing clip, whose
name appears beside the controls.

- **Hold peaks:** keep the highest measured level in each frequency band as a
  separate gold trace. Current levels continue moving underneath it.
- **Reset peaks:** clear the held trace; capture resumes with the next update.
  Turning Hold peaks off also clears it.

Current levels clear when audio stops, ends, or fails. Held peaks remain for
inspection until reset, disabled, or a new clip starts; each new audition starts
a fresh measurement. The toggle is session-only. Spectrum analysis uses the
`spectrum` element from GStreamer's Good plugins, already in the development
shell. If that element is unavailable, playback still works and the tab reports
**Live spectrum unavailable**.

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
GTK_A11Y=none GDK_BACKEND=x11 GDK_DEBUG=no-portals GSK_RENDERER=cairo GSETTINGS_BACKEND=memory xvfb-run -a -s '-screen 0 1600x1000x24' cargo test -- --include-ignored --test-threads=1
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
It verifies the full-width visualizer layout, divider resizing, waveform pixels,
spectrogram pixels, lazy loading and tab switching, selection changes during
decoding/playback, playhead cleanup, and rescan updates. Spectrogram unit tests
check known tones, stereo phase, silence, short clips, tails, and bounded storage.
Live spectrum checks use changing opposite-phase stereo tones to verify actual
playback-clock updates, current/held drawing, hold/reset controls, and cleanup
on completion, Escape, errors, replacement, and window close.
The GUI test runs in a subprocess with private XDG config/data/cache directories
set before GTK starts, so it never loads the user's recent-file history.
It also checks paused/resumed library BPM analysis, cached results across windows,
file-change invalidation, BPM sorting and intersecting filters, playback behavior,
and cancellation on close. BPM unit tests cover known synthetic tempos,
opposite-phase stereo, short/silent/corrupt audio, persistence, cancellation,
non-UTF8 paths, and database failures.
Column checks open the real dropdown, toggle every column, preserve selection,
sorting and playback, restore saved visibility, and verify failed-write rollback.
Vim checks cover row and folder navigation, scrolling, first/last jumps, interrupted
prefixes, filtered/sorted results, search focus, and unchanged text-field input.

## Incremental plan

Each slice should remain runnable and receive its own commit.

1. **Application foundation:** Rust/GTK shell, development environment, GUI smoke test.
2. **Folder browsing:** add sample roots, recursive discovery, directory tree, sortable list.
3. **Search:** fuzzy matching across names and paths.
4. **Labels:** persistent, editable tags and tag filtering/sorting.
5. **Auditioning:** quick playback from the list and keyboard controls.
6. **Visualization:** waveform and frequency spectrum during playback.



Other ideas:

- volume slider
- automatic tagging 
  - BPM recognition?
  - filename parsing?

The foundation, folder browsing, fuzzy search, keyboard auditioning, waveform,
spectrogram, and live spectrum visualization are implemented. Editable labels
remain a separate slice.
The audio backend is independent of the interface; its decoding tests use a
silent sink and do not need speakers or an audio server.
No web frontend or database server is needed; SQLite stores derived BPM metadata.

## Layout

- [src/catalog.rs](src/catalog.rs): filesystem discovery and directory hierarchy.
- [src/bpm.rs](src/bpm.rs): background tempo analysis, SQLite cache, and BPM filter rules.
- [src/config.rs](src/config.rs): source-folder validation and atomic settings writes.
- [src/theme.rs](src/theme.rs): scoped accent styling and native GTK color fallback.
- [src/playback.rs](src/playback.rs): asynchronous GStreamer playback and decoding tests.
- [src/waveform.rs](src/waveform.rs): bounded-memory waveform decoding and peak tests.
- [src/spectrogram.rs](src/spectrogram.rs): streaming FFT analysis and heat-map colors.
- [src/spectrum.rs](src/spectrum.rs): playback-clock frequency frames and peak-hold state.
- [src/live_spectrum.rs](src/live_spectrum.rs): live analyzer drawing and peak controls.
- [src/visualizers.rs](src/visualizers.rs): visualization tabs, drawing, and background loading.
- [src/search.rs](src/search.rs): reusable, case-insensitive fuzzy matching and unit tests.
- [src/views.rs](src/views.rs): virtualized GTK folder tree and sortable sample table.
- [src/ui.rs](src/ui.rs): window, source actions, background tasks, and GUI integration test.