# PeekNib

**English** | [简体中文](README_zh.md)

**A keyboard-first file viewer and plain-text writing app built with [oxiview](https://github.com/oxiview/oxiview).**

Open a Markdown file, pipe in a Git diff, or browse a large CSV without leaving your terminal workflow. PeekNib draws its own desktop interface without a WebView. Files open in **Read** by default. Press `i` to start typing in an editable document or `⌘3` to see the source and preview side by side.

[Quick start](#quick-start) · [Build a DMG](#build-a-macos-dmg) · [Views and skins](#views-and-skins) · [Keyboard guide](#vim-and-keyboard-controls) · [Supported formats](#file-previews) · [Writing](#writing-a-manuscript)

![PeekNib displaying a Markdown passage and table in the Porcelain skin](docs/assets/porcelain.png)

## Quick start

Development and testing currently focus on macOS. Install Rust via rustup and the Xcode Command Line Tools, then run these commands from the repository root. [rust-toolchain.toml](rust-toolchain.toml) pins the Rust toolchain. Cargo fetches oxiview from crates.io, so a separate framework checkout is unnecessary.

```sh
cargo build --release --locked
./target/release/peeknib README.md
```

To put `peeknib` in Cargo's binary directory, run `cargo install --locked --path .`. With that directory on your `PATH`, try any of the following commands.

```sh
peeknib
peeknib src/main.rs
git diff | peeknib
printf '# Chapter One\n\nThe rain stopped.\n' | peeknib -f md
printf 'name,score\nAda,97\nLin,95\n' | peeknib -f csv
peeknib --theme dark Cargo.toml
peeknib --editor 'code --goto {file}:{line}' README.md
peeknib --reuse README.md
peeknib --snapshot preview.png README.md
```

- Run `peeknib` without a path in an interactive terminal to open the welcome screen. Press `o` to choose a file, or drop a file or manuscript folder into the window. PeekNib opens the first dropped path.
- With no path and piped input, PeekNib reads stdin through EOF into a temporary file before opening the preview. Pass `-` to request stdin explicitly. Use `-f` or `--format` with an extension to override detection.
- Use `--snapshot` to render one frame to a new PNG without opening a window. It refuses to overwrite an existing file and cannot be combined with `--reuse`.

## Build a macOS DMG

On an Apple silicon Mac with rustup and Xcode Command Line Tools installed, double-click [`scripts/package-macos.command`](scripts/package-macos.command) in Finder or run it from the repository root.

```sh
./scripts/package-macos.command
```

The script builds a locked release for `aarch64-apple-darwin`, checks the architecture, assembles and signs `PeekNib.app`, then creates and verifies `dist/PeekNib-<version>-arm64.dmg`. Open the DMG and drag PeekNib into Applications. To install the CLI on your `PATH`, use the separate `cargo install` command above.

The script uses an ad hoc signature for local builds. It requires no developer certificate and does not submit the app for Apple notarization.

In Finder, choose **Open With → PeekNib**. PeekNib registers 48 extensions. It can edit local Markdown (`.md`, `.markdown`, `.mdx`) and plain text (`.txt`) within the writing limits below, and offers read-only preview for the other 44 extensions. Selecting multiple files opens them in separate buffers, up to 32 in the window. To make PeekNib the default for one file type, select a file in Finder and choose **Get Info → Open with → PeekNib → Change All**.

## Views and skins

The current desktop interface uses Simplified Chinese. The three view buttons are 阅读 (Read), 写作 (Write) and 对照 (Split).

On first launch, PeekNib uses the **Porcelain** skin and the **Read** view. The skin button and the view switcher at the top right work independently. Both skins use native oxiview Luminous controls, support light and dark appearances, and include their artwork for offline use.

- **Porcelain** centers the text beneath a floating toolbar on a softly lit background. A decorative nautical chart appears beside a leading Markdown H1 when space permits.
- **Islet** places the page over a misty seascape, with a frosted navigation panel and a floating toolbar below the page.
- **Split** shows numbered source lines on the left and a live preview on the right. The preview follows committed input, including IME confirmations. Scroll either pane, click a preview row to locate its source, or drag the divider to resize the panes. Switching views preserves your draft, selection and undo history. Only saving writes the draft to disk.

Write is available for local UTF-8 Markdown and plain text. Code, structured text and piped text can open in read-only Split. Write and Split accept initial content up to 512 KiB. Indexed files, datasets, images and PDFs use dedicated viewers.

```sh
peeknib --skin porcelain --view read README.md
peeknib --skin islet --view write chapter.md
peeknib --view split --theme dark README.md
peeknib --skin islet --view split README.md
```

The skin button saves your choice in `~/.peeknib/skin`. The `--skin` option overrides it for one launch and accepts `a` for Porcelain and `c` for Islet. New windows start in Read unless you specify `--view`. A window receiving a `--reuse` request keeps its own settings.

## Vim and keyboard controls

**Vim mode is on by default.** Toggle it with `⌘⇧V`, use the `⌘K` command palette, or type `:set novim` and press Enter in Normal mode. PeekNib remembers this setting in `~/.peeknib/vim`. Pass `--no-vim` or `--vim` to override it for one launch.

The native editor implements a subset of Vim commands. It requires no Neovim installation and loads no local Lua configuration or plugins. With Vim mode off, Write accepts text immediately. In Read, `v` opens Split, `b` toggles the sidebar, `e` opens your external editor, `0` resets zoom and Space pages down immediately.

On macOS, hold `⌘`, `Ctrl` or `Option` to reveal shortcut hints beside available controls. For example, a `⇧S` hint while holding `⌘` means to press Shift and S while keeping Command held.

### Files, buffers and navigation

Space is the leader key. In Read or Normal mode, press each key in sequence. From Insert mode, press Esc first. A single Space in the reading pane pages down after about 850 ms. Use `Ctrl+F` to page down immediately.

| Keys | Action |
| --- | --- |
| `Space f f` or `⌘P` | Find files recursively from the current file's directory, or the working directory when no local file is open. Enter a relative path or a fuzzy filename. |
| `Space s g` or `⌘⇧F` | Search the text buffers open in this window, including unsaved drafts. This excludes unopened files, media and indexed datasets. |
| `Space b b` or `⌘⇧B` | List buffers and their modified state. Press Enter to switch. |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous buffer. With only one buffer, cycle panes. |
| `Shift+L` / `Shift+H` | Next / previous buffer. The alternatives are `⌘⇧]` and `⌘⇧[`. |
| `Ctrl+O` / `Ctrl+I` | Move back / forward in jump history, restoring the file, view, line and column. |
| `Option+Tab` / `Option+Shift+Tab` | Cycle forward / backward through the sidebar, source, preview and notes. In Normal mode, `Tab` and `Shift+Tab` also work. |
| `Ctrl+H` or `Ctrl+K` / `Ctrl+J` or `Ctrl+L` | Focus the previous / next pane. You can also press `Ctrl+W` followed by `h`, `k`, `j` or `l`. |
| `Ctrl+W` then `v` / `o` / `w` | Open Split / return to one pane / cycle focus. |
| `Ctrl+W` then `<` / `>` / `=` | Narrow the focused pane / widen it / set equal widths. |
| `Space e` or `⌘B` | Toggle the sidebar. Use `j` and `k` to move, Enter to select and Esc to return to the document. |

In a picker, use the arrow keys, `Ctrl+P` / `Ctrl+N`, `Ctrl+K` / `Ctrl+J`, or `Shift+Tab` / `Tab` to move. Press Enter to open or Esc to cancel. The file picker skips hidden entries and honors ignore rules by default. Include a dot-prefixed component such as `.env` or `src/.config` to search hidden entries. The picker indexes up to 50,000 files and shows up to 1,000 results.

Each window keeps up to 32 buffers and 256 jump locations. PeekNib watches the active file and checks the disk again when you return to a buffer. Buffers, undo history and jump history last for the current session.

### Reading and editing

| Keys | Action |
| --- | --- |
| `h j k l` · `w e b` · `0 ^ $` · `gg G` | Move by character, line, word or document boundary. The status area shows the mode, line and column. |
| `v` / `V`, motion, `y` | Select characters / whole lines, then copy. In Read, `⌘C` also copies. Esc clears the selection. |
| `*` / `#` | In Read, find the next / previous matching row for the word under the cursor. |
| `i a I A o O` | Enter Insert mode in the editor. Esc returns to Normal mode. |
| `x dd dw cc cw yy p P` | Delete, change, copy or paste. Buffers in the same window share the unnamed register. |
| `ciw diw yiw` · `aw` | Change, delete or copy the current word. Use `aw` to include adjacent whitespace. |
| `3j` · `2dd` · `10gg` · `%` · `J` · `r` · `.` | Use counts, match brackets, join lines, replace a character or repeat a common edit. |
| `u` / `Ctrl+R` | Undo / redo. The alternatives are `⌘Z` and `⌘⇧Z`. |
| `:w` / `:wq` / `:x` | Save / save and close the current buffer. If saving fails, the draft stays open. |
| `:q` / `:bd` / `:q!` | Close the current buffer. Closing the last buffer exits the window. **`:q!` discards unsaved changes in the current buffer.** |
| `:wa` / `:qa` / `:wqa` | Save all / quit if all buffers are clean / save all and quit. A conflict stops the operation. Earlier successful saves remain on disk. |
| `:ls` / `:bn` / `:bp` / `:42` / `:noh` | List buffers, switch to the next or previous buffer, jump to a line by number, or clear search highlights. |

Reading selections are limited to 4 MiB. Virtual datasets also limit selections to 4,096 rows. Copied table rows use tabs between cells so you can paste them into a spreadsheet.

## File previews

| Input | Preview |
| --- | --- |
| Markdown, MDX, TXT | Markdown headings, outline, quotes, lists, tasks, code blocks, tables and inline styles. MDX renders as Markdown without running scripts or loading external images. TXT displays plain text. |
| Code and patches | Lexical highlighting, line numbers, brace folding, colored additions and deletions, and navigation between diff hunks. |
| JSON, YAML, TOML | Collapsible trees and copyable paths. Invalid input and unsupported YAML aliases fall back to source with a warning. |
| Logs and large text files | A sparse index supports on-demand reads. Text over 4 MiB, 50,000 lines or 64 KiB on any one line switches to indexed preview. |
| CSV, TSV | The first record supplies the headings. The viewer handles quoted and multiline fields, samples column widths and supports horizontal scrolling and filtering. |
| SQLite | Read-only browsing of ordinary tables, with table switching, cached pages and filtering. The viewer never executes user-supplied SQL. |
| SVG, PNG, JPEG, WebP, PDF | Zoom, pan and a transparency grid. PDF rendering uses Core Graphics on macOS. |

By default, a background worker checks file metadata every 220 ms and reloads after changes settle for 70 ms. It detects atomic replacements and SQLite WAL changes. For text, PeekNib tries to restore the first visible row by matching its content and source line. Use `--no-watch` to disable automatic refresh.

### Preview shortcuts

| Keys | Action |
| --- | --- |
| `⌘1` / `⌘2` / `⌘3` | Read / Write / Split. In Read, press `i` to enter Insert mode directly on an editable file. |
| `⌘⇧S` or `s` in Read | Switch between Porcelain and Islet. |
| `⌘K` | Open the command palette. Use arrows to select, Enter to run and Esc to close. |
| `o` / `⌘E` / `r` | Open a file / launch the external editor / reload. |
| `j k` / `h l` | Move the reading cursor. With Vim off, scroll vertically / horizontally. Arrow keys, the mouse wheel and trackpad also work. |
| `gg` / `G` | Go to the beginning / end. |
| `Ctrl+F` / `Ctrl+B` | Page down / up. You can also use Page Down and Page Up, or `]` and `[` for PDF pages. |
| `Ctrl+D` / `Ctrl+U` | Scroll down / up half a viewport. |
| `Ctrl+E` / `Ctrl+Y` | Scroll down / up 32 logical points. |
| `/` or `⌘F`, then Enter | Highlight matching rows. CSV, TSV, SQLite and indexed files use literal filtering. Matching ignores ASCII case. |
| `n` / `N` | Go to the next / previous matching row. |
| `⌘L` | Jump to a source line, a row in filtered results or a PDF page. |
| `⌘B` / `Tab` | Toggle the sidebar / cycle focus. |
| `z` / `y` | Fold the active row / copy its structured path or text. Click a row to activate it. |
| `+` / `-` / `⌘0` | Zoom in / out / reset. Drag to pan an image. Press `a` to toggle the transparency grid. |
| `t` / `?` | Switch light and dark appearances / show keyboard help. |
| `Esc` / `q` | Dismiss the current panel or clear search highlights. Press `q` in Read to quit if all buffers are clean. |

Keyboard paging, jumps, outline navigation, search and discrete mouse-wheel input animate at the display's refresh cadence. Repeated keys extend the target. A reversal or trackpad gesture takes over immediately. Trackpads keep their native momentum. System Reduce Motion makes keyboard jumps immediate.

Markdown table cells wrap independently and support alignment, `<br>` and inline styles. Scroll horizontally with the trackpad to reach additional columns.

PeekNib chooses the external editor from `--editor`, then `VISUAL`, then `EDITOR`, then the platform default. It splits the command into arguments and launches the program without a shell. The placeholders `{file}` and `{line}` expand to the path and current line. If the command omits `{file}`, PeekNib appends the path.

## Writing a manuscript

Run `peeknib ./manuscript` to browse Markdown and TXT chapters sorted by relative path. Numbered names such as `01-volume/001-arrival.md` keep the reading order explicit. The scanner skips hidden entries and symbolic links, descends up to eight levels, and accepts up to 10,000 chapters. Reopen the folder to pick up new chapters.

- Press `i` to edit an eligible file. The native editor supports IME composition, selection, clipboard operations and undo.
- Save with `⌘S` or `Ctrl+S`. PeekNib compares the original content with the file on disk before replacing it via a temporary file in the same directory. If another program changed the file, your draft stays in memory. Copy it before resolving the conflict. **There is no autosave or crash recovery.**
- With Vim enabled, Esc leaves Insert mode and `⌘1` returns to Read. With Vim off, Esc can also return to Read. Unsaved changes block window closure. **`Shift+Esc` explicitly discards the active draft.** Refreshes, file drops and reuse requests preserve unsaved work.
- `F2` toggles focus mode, which emphasizes the current paragraph and keeps the caret near the lower middle of the window when possible. `F3` opens another chapter or reference file for comparison.
- Counts include non-whitespace Unicode characters, punctuation and markup. On entering Write, PeekNib counts the remaining chapters in the background. It omits the book total if a chapter is unreadable or exceeds 4 MiB. Today's net change combines saved changes across documents and the current draft. Only the local date and net count are stored in `~/.peeknib/writing-count`.

## Optional writing assistant

The assistant is off by default. Pass `--assistant 'your-command --options'` to select a trusted executable. When you request assistance, PeekNib sends instructions and an excerpt to its stdin and reads streaming UTF-8 text from stdout. If the command uses a cloud service, it may send that excerpt to the provider.

- Press `F4` to continue writing or `F5` to review character consistency, chronology and pacing. Both use the selection when present. Otherwise, continuation uses text before the caret and review uses the active chapter. Only the last 32 KiB of the excerpt is sent. Other chapters and reference panes are excluded.
- Review suggestions inline and in the side panel. Press `F6` to accept a completed continuation, `F7` to retry or Esc to dismiss the panel from Normal mode. Accepted text is inserted at the original caret or after the selection and still requires a save. Editing the draft invalidates the proposed insertion. Review notes stay separate from the manuscript.
- Each response is limited to 32 KiB and 120 seconds. The app includes no model, account or key management.

## Colors and window reuse

Use `--theme auto`, `--theme light` or `--theme dark`. The default follows the system. Supply a TOML file up to 64 KiB with `--palette colors.toml`. Omitted colors inherit the built-in values.

```toml
[light]
accent = "#235b9b"
tint = "#e5effa"

[dark]
accent = "#88bfff"
tint = "#253a55"
```

Available keys are `bg`, `panel`, `ink`, `dim`, `line`, `accent`, `tint`, `warm`, `red`, `minus`, `blue`, `violet` and `mark`.

On Unix, run `peeknib --reuse README.md` to start a receiving window. Run `git diff | peeknib --reuse` from a second terminal to send a new preview. The receiver keeps its own theme, editor and assistant settings. External tools can use the same CLI. The private socket at `~/.peeknib/preview.sock` accepts paths up to 16 KiB and forwarded stdin up to 128 MiB. Success indicates that the request was queued. The receiver will ignore a request while the active draft is dirty, IME composition is in progress or a picker is open.

## Implementation and verification

- [src](src) contains the CLI, loaders, file watcher, IPC, native scenes, input handling and writing tools.
- [crates/format](crates/format) produces styled rows with source lines, fold ranges and structured paths.
- [crates/data](crates/data) indexes files and provides table browsing and read-only SQLite queries.
- [crates/media](crates/media) decodes bitmaps and renders SVG and PDF pages.
- [crates/modifiers](crates/modifiers) observes app-local modifier changes on macOS for shortcut hints.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

### Preview limits

| Resource | Limit |
| --- | --- |
| Markdown tables | 256 columns per table and 131,072 cells across the document. Larger tables trigger a source fallback. |
| CSV, TSV and SQLite | 256 columns and about 1 KiB of displayed text per cell. Decoded CSV and TSV records are limited to 1 MiB. |
| Indexed text | About 16 KiB of displayed text per line. Initial indexing and filtering can take time. |
| SQLite queries | About five seconds per query. Distant jumps in filtered data may scan many rows. |
| SVG and other media | 16 MiB per SVG and 128 MiB for other media. Vector previews rasterize again on zoom, up to 3,800 pixels on the longest side. |

Headless tests exercise CPU rendering and the event loop. They do not measure native cold-start performance.
