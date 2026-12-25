# Undertone

A music player in Rust and [GPUI](https://gpui.rs), for people who like foobar2000's way of
working. It is an independent program: it contains no foobar2000 code or artwork, is not
affiliated with it, and cannot load its components.

## Run

    cargo run --release -- [files, folders or .m3u8]

Debian/Ubuntu build packages: `libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev
libxcb1-dev libx11-xcb-dev libwayland-dev libfontconfig-dev cmake clang pkg-config`.
A Vulkan driver is needed at run time.

## Formats

MP3, FLAC, Ogg Vorbis, AAC and ALAC (M4A), WAV, AIFF, CAF, MKA. Not supported: Opus,
Musepack, WavPack, APE, DSD, CUE sheets, network streams.

## Layout

View > Layout has five starting points, from playlist-only to three columns; each panel, the
tabs and the status bar can also be toggled. Right-click the column header to choose columns.
View also has four palettes and a roomier row height. On narrow windows the right column folds
into the left one.

## Title formatting

Used for columns, groups and the now-playing line (Preferences > Display).
`%field%` inserts a field, `[...]` prints only if a field inside exists, `'...'` is literal.
Functions include `$if $if2 $if3 $ifequal $ifgreater $select $and $or $not $add $sub $mul $div
$mod $num $upper $lower $caps $left $right $substr $pad $replace $trim $abbr $swapprefix`.

## Library search

Plain words, or `artist HAS mira AND date GREATER 2020`. Operators: `HAS IS GREATER LESS
PRESENT MISSING`, joined with `AND OR NOT` and parentheses. Enter turns hits into a playlist.

## Files

Settings are kept in `~/.config/undertone` (`UNDERTONE_DIR` overrides it).
`UNDERTONE_OUTPUT=null` plays silently, for testing.

| File | Contents |
|---|---|
| `audio.rs`, `dsp.rs` | decoding, gapless ring buffer, resampler, equaliser, spectrum |
| `track.rs`, `library.rs`, `playlist.rs` | tags, scanning, tree, playback order, undo, M3U |
| `titlefmt.rs`, `query.rs` | the two small languages |
| `app.rs`, `view.rs`, `dialogs.rs`, `widgets.rs` | application state and GPUI interface |
