# Lambo Movie Cut Tools

**Cut one video. Add subtitles. Done.**

A minimal GTK4 video cutter for Linux: mark the parts to drop, drop them, burn in (or rewrite) subtitles, export. No playback, no tracks, no timeline maze — just a static frame preview and a frame-accurate timeline.

[中文说明](README.zh-CN.md) · [AUR install](#install) · [Keywords](#keywords--topics)

## Why it exists

Most video editors are built for making films. If all you need is to **cut a few segments out of a video and add subtitles**, they bury you under tracks, effects, transitions and render dialogs you will never use.

Lambo Movie Cut Tools was written out of that frustration. It follows the Unix idea: **one program, one job, done well**. It does exactly one thing — cut a single video by marking segments, with subtitle handling on the side — and leaves the heavy lifting to `ffmpeg`.

Consequences of that choice, on purpose:

- **No playback.** A static frame preview is enough to find a cut point, and it keeps the UI small and precise.
- **No tracks, no effects library, no color grading.** One timeline, one video, one optional subtitle file.
- **No configuration maze.** Sensible defaults (frame step, quality presets, output directory); only a few knobs when you need them.
- **Frame-accurate.** Zoom all the way in and you get frame view: one narrow bar per frame. Click a frame, mark it, done.

## Who is it for

You have one video and want to **remove unwanted parts**, **keep the rest**, and **add subtitles** — quickly, precisely, without learning an editor. Lectures, screen recordings, talks, course videos, downloaded clips, meeting recordings.

If you need multi-track editing, transitions between clips or color grading, use a full editor. If you need to trim and subtitle one video in a few clicks, use this.

## Features

- Load any video `ffmpeg` can read; optional SRT/VTT subtitles drawn on the preview frame at that timestamp.
- Click/drag a precise timeline to seek; step by N frames or N seconds; jump to `00:01:02.500`.
- Add markers, select the colored segment band, toggle "deleted"; deleted segments are excluded from export.
- Subtitle remapping across cuts: shifted, trimmed and split to match kept segments; burn in via libass or write a new `.srt`.
- Frame view for frame-exact cut points; horizontal scrollbar when zoomed; zoom in / out / fit.
- 7 quality presets (original / high / normal / high compression / streaming / mobile / small) or custom ffmpeg parameters.
- 5 join modes (direct, fade, crossfade, slide, blank); audio handled automatically.
- Save / load project as readable JSON: **Save** writes back to the loaded project file, **Save As** picks a new one.
- Bilingual UI (中文 / English); hover tooltips on every button showing its function and shortcut; About dialog.
- Window stays within screen width; the marker strip scrolls horizontally with left/right hints instead of stretching the window; the timeline scrollbar shows left/right hints when zoomed.
- Marker strip shows only numbers (`Start 1 2 3 … End`): hover for the timestamp, click to seek the playhead to that marker. The **Playhead** button (`I`) scrolls a zoomed timeline back to the playhead.
- Settings: subtitle color, UI font and UI font size (system font dropdowns), blank-join color (applies to the *Insert blank* join mode), max subtitle lines (default 2, extra lines folded with `...`), plus subtitle font picked from installed fonts.
- The same embedded icon is used for the window corner, taskbar and desktop launcher (AUR installs SVG/PNG icons and the `.desktop` file).

## Install

Arch Linux (AUR):

```bash
yay -S lambo-movie-cut-tools
```

Runtime requirements: GTK 4.10+, `ffmpeg`/`ffprobe` with libass and libx264 support.

## Build

```bash
cargo build --release
cargo test
./target/release/movie_cut
```

## Quick usage

1. **Load Video** (optional: **Load Subs**).
2. Seek with the timeline, frame/time steps or the jump box; click **+ Marker** at each cut point.
3. Click a colored segment in the band, then **Toggle Delete Selected** to drop it.
4. **Export**: choose subtitle handling + quality preset, then **Start Export**. Output `<video>_cut.mp4` (and `.srt` if requested).
5. **Save** (`Ctrl+S`) to resume later; **Save As** (`Ctrl+Shift+S`) for another file. `M` marker, `N` delete nearest marker, `D` toggle delete on the selected segment.

## Keyboard shortcuts

| Key | Action |
|---|---|
| `←` / `→` | Step by the configured frame count |
| `Ctrl+←` / `Ctrl+→` | Step by the configured seconds |
| `Home` / `End` | Jump to start / end |
| `M` / `N` | Add marker / delete nearest marker |
| `D` | Toggle "deleted" on the selected segment |
| `+` / `-`, `F`, `V` | Zoom in / out, fit window, frame view |
| `I` | Scroll the timeline view back to the playhead |
| `Ctrl+S` / `Ctrl+Shift+S` | Save project / Save As |
| `Ctrl+O` / `Ctrl+Shift+O` | Load project / Load Video |
| `Ctrl+E` / `Ctrl+G` / `Ctrl+Q` | Export / focus jump box / quit |

Letter and arrow shortcuts are ignored while typing in an input field; every button also shows its shortcut in a tooltip.

## Keywords / topics

`video-cutter` `cut-video` `trim-video` `remove-video-segments` `frame-accurate` `subtitle` `burn-in-subtitles` `subtitle-remap` `srt` `vtt` `ffmpeg-gui` `gtk4` `rust` `linux` `arch-linux` `aur` `minimal-video-editor` `static-frame-preview` `no-playback` `unix-philosophy`

## Author & license

sinbud2004 &lt;sinbud2004@gmail.com&gt; · MIT · <https://github.com/Paul-sinbud2004/lambo-movie-cut-tools>
