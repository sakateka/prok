# prok

A terminal UI for reviewing Git diffs locally, with GitHub-style "viewed"
marks that survive restarts.

Run `prok` with ordinary `git diff` arguments, go through the files, and
mark each one as reviewed. When you come back after the branches have moved,
marks stay on files whose content did not change and are dropped from files
that did.

- Any comparison `git diff` accepts: working tree, `--cached`, refs, ranges,
  merge-base, blobs, `--no-index`.
- Native rendering with syntax highlighting and intraline change emphasis.
- Go to definition, references, documentation and definition previews without
  an LSP, built on tree-sitter and [riptags](https://crates.io/crates/riptags).
- Line and range comments saved to a Markdown file you can hand to a person or
  an AI agent.
- Vim or Emacs keybindings, all remappable.
- A single binary. The only thing it needs at runtime is `git`.

## Install

Requires Rust 1.95 or newer.

```sh
cargo install --path . --locked
```

The executable is named `prok`. Existing configuration, state, notes, comments,
and the `review-classic` theme retain their previous names for compatibility.

## Usage

Everything after the first `--` goes to `git diff` unchanged, including Git's
own `--` path separator:

```sh
prok -- HEAD                  # working tree against HEAD
prok -- --cached              # staged changes
prok -- main feature          # two branches
prok -- main...feature        # changes since the merge base
prok -- main feature -- src/  # limited to a path
prok --keymap emacs -- HEAD
```

`prok --help` lists every action with its current key bindings.

## Keys

Vim keymap (default):

| Key | Action |
| --- | --- |
| `j` / `k`, arrows | Move between files, or the cursor in a diff |
| `Enter` / `Space` | Open the selected file's diff |
| `Ctrl-J` / `Ctrl-K` | Next / previous file's diff |
| `Tab` | Switch pane |
| `m` | Toggle the file's reviewed mark |
| `a` | Toggle between the diff and the new side only |
| `f` | Open the complete captured file at the current diff line; press again to return |
| `:set nowrap` | Toggle soft line wrapping in previews (saved in configuration) |
| `:help` | Open in-app help |
| `v` / `V` | Start, switch or end a characterwise / linewise selection |
| `y` | Copy the selected code to the clipboard |
| `c` / `dc` | Add or edit / delete a comment on the line or the selection |
| `Alt-N` | Show notes for the selected file or current diff line |
| `:set virtualtext` / `:set novirtualtext` | Show / hide automatic comment and note previews |
| `gd` / `gr` | Definition / references under the cursor |
| `K` / `P` | Show the documentation / preview the definition |
| `Ctrl-O` | Go back |
| `/` | Search the open diff as you type; `Enter` keeps it, `Esc` restores |
| `*` / `#`, `n` / `N` | Search the word under the cursor; next / previous match |
| `g/` | Search symbols |
| `[` / `]` | Old / new side |
| `:` | Command line, e.g. `:colorscheme Dracula` |
| `Alt-P` | Command palette |
| `?` | Open in-app help; `/` searches, arrows select, `Esc` closes it |
| `Esc` / `q` | Close the view; `q` in the file list quits |
| `,q` | Quit from anywhere |

Usual Vim motions work in diffs: `w b e`, `0 ^ $`, `gg G`, `Ctrl-U/D/B/F`,
counts. Use `:set cursorline` or `:set nocursorline` to show or hide a subtle
underline on the selected file and the active diff cursor row. This setting is saved
in the configuration file. Use `:set wrap` to enable wrapping and `:set nowrap` to toggle it; wrapping is saved too. `:set appearance.colorscheme=<name>` saves the theme.
`/` searches literal text in the focused preview like Vim's incremental search:
the cursor jumps to the next match while you type and every match is
highlighted, the one under the cursor in a distinct color (also after `n` / `N`
and `*` / `#`). A lowercase query ignores case; any capital letter makes it
case-sensitive. `Enter` keeps the search for `n` / `N` (an empty query repeats
the previous search) and `Esc` restores the cursor and scroll position.
The Emacs keymap uses `Ctrl-N/P/B/F`, `Alt-.`, `Alt-?`, `Alt-,` and
`Alt-X` instead, `Ctrl-S` to search the diff and `/` to search symbols, and
`Ctrl-Space` / `Alt-W` to select and copy. Shortcuts keep working with a Russian, Ukrainian or
Belarusian keyboard layout active, as with Vim's `langmap`. Keys that already
type ASCII are not translated: on a Russian layout the `/` key types `.`, so
bind the action on `/` to `.` if you want it there: `search = "."` in the Vim
keymap, `search_symbols = "."` in the Emacs keymap.

## Selecting and copying

Selection works like Vim's visual mode in any preview: `v` selects characters,
`V` whole lines, and motions and counts extend the selection. `y` copies it and
ends the selection, `Esc` cancels, `c` comments on the lines it covers. Copied
text is the original text: diff lines keep their `+`/`-`/space markers, selected
hunk and file headers are copied as Git shows them, source views copy the
source lines, and tabs, Unicode and backslashes stay as they are. Views without
source lines, such as documentation or original Git output, copy their
displayed text.

Copying uses the OSC 52 terminal sequence, so it also works over SSH. The
terminal has to allow clipboard writes (most do; in tmux, enable
`set -g set-clipboard on`). Selections over 1 MiB are not copied.

## Review marks

Files show `-` while pending and `+` with a dimmed name once reviewed. Marks
are saved immediately to `$XDG_STATE_HOME/review/` (by default
`~/.local/state/review/`), separately for each worktree (or canonical current
directory outside Git). Marks follow each file's displayed diff across argument
changes, including `-M HEAD` and `-M origin/main`. Added, removed and displayed
context bytes, paths and missing-newline markers matter; index hashes, modes,
hunk line numbers and undisplayed content do not. Binary marks follow the
printed notice. Explicit unmarking applies across arguments too. Older state
files are left untouched and their marks are not imported.

Cycling with next/previous file remembers each diff's cursor, vertical and
horizontal scroll, and after-changes mode. On exit these positions are saved
for the current comparison, and the last file reopens on restart if its diff
has not changed. Positions are clamped to the viewport when resized.
The file list summary shows totals for the comparison and `current` additions
and deletions for the selected file.

In a diff, `f` opens the captured old or new file corresponding to the cursor
line; on a context line it uses the selected side (`[` / `]`). On a header it
opens the selected side at the start of the file. `f`, `Esc`, or `Ctrl-O`
returns to the diff at its previous position. Full-file views use the captured
comparison bytes, including text beyond the normal preview row and line limits.
Large files use basic coloring and load visible rows on demand. Search and copy
work on the captured text; the 1 MiB copy limit still applies. Git-classified
binary files, missing sides, non-UTF-8 text and comparisons without complete
source proof cannot be opened, and the status bar explains why. Code navigation
is available only for sources included in the navigation index.

prok never writes to the repository, the index, refs or Git configuration.

## Comments

By default, moving the diff cursor onto a marked line shows its comment and
notes in a floating window above or below the line. It never takes focus or
moves the diff. Move away to dismiss it. `:set novirtualtext` disables these
previews without hiding the markers; `:set virtualtext` restores them. The
setting is saved in configuration.

Press `c` in a diff to comment on a line, a `v` or `V` selection or the whole
file (on its header). The comment editor wraps long lines to fit its window without
inserting line breaks, and supports readline cursor movement and editing
shortcuts, including Ctrl-A/E/B/F/P/N and Alt-B/F. Comments are written to `review-<arguments>.comments` in the
current directory: Markdown with front matter describing the comparison, and
the reviewed excerpt next to each comment. On restart they are loaded again,
and any whose lines have changed are flagged as outdated.

## Notes

At startup, prok reads `review.notes` from the repository or worktree root.
Each note starts with a header containing a root-relative path and one-based
line and character positions. The following lines contain its text:

```text
#src/main.rs:12:3
Check this branch.
#src/lib.rs:5:1
Another note, possibly spanning
multiple lines.
```

A text line cannot begin with `#`, which starts a new header. Notes are
read-only in prok. 📝 marks files and new-side diff lines with notes; it
appears to the left of 💬 when both are present. Press `Alt-N` to show all
notes for the selected file, or the notes on the current diff line. Scroll
with arrows, Page Up/Down or the mouse wheel; `Esc` closes the window.
Note and comment markers on the diff line under the cursor are highlighted.
Run `prok --help notes` for the notes format and controls.

## Code navigation

Definitions, references, documentation (`K`) and definition previews (`P`)
work for Rust, C, C++, Go, Zig, Python and shell, with outlines for YAML and
JSON. Navigation is syntax-based, so results are candidates rather than
resolved bindings. Everything reads the compared revisions rather than your
checkout, so the old side works too.

`gd` and `gr` open their results in a floating window titled with the symbol
and the result count. Results are grouped by file, each group under a header
with the path, an `old`/`new` badge and its count, and each result shows its
syntax-highlighted line with the symbol underlined. A highlighted preview of
the selected result's file sits beside the list, or below it in narrow
terminals, and follows the selection. `j` / `k`, the arrows, page keys or the
mouse wheel select; a click selects a result (a click on a file header selects
its first result), `Enter` or a double-click opens it, `Esc` returns and `[` /
`]` search the old / new side. After opening a result, `Ctrl-O` goes straight
back to where `gd` or `gr` was pressed; the result window does not reappear.
`:set icons` shows Nerd Font file icons before the file headers and
`:set noicons` hides them; the setting is saved in the configuration.

Highlighting covers the same languages plus TOML, Meson and Just through tree-sitter, and
everything else bat supports through syntect. Systemd service files, YAML and
service Jinja templates, C header templates, and Dockerfile variants are also
recognized. Rustdoc fenced Rust examples and C
preambles attached to Go cgo imports also receive embedded syntax highlighting.

## Configuration

`$XDG_CONFIG_HOME/review/config.toml` (by default `~/.config/review/config.toml`),
or a file passed with `--config PATH`:

```toml
[features]
keymap = "vim"       # or "emacs"
readline = true      # Ctrl-A/E/N/P and Alt-B/F in diffs

[appearance]
colorscheme = "gruvbox-baby"
cursorline = true     # underline the current file and diff row
virtualtext = true    # float comments and notes at the diff cursor
wrap = false          # wrap preview lines
icons = false         # Nerd Font file icons in definition/reference results

[keybindings]
toggle_mark = "m"
go_to_definition = "gd"
next_file_diff = "ctrl-j"
toggle_after_changes = ""  # an empty string disables an action
open_full_file = "f"

[keyboard]
layouts = ["ru", "uk", "be"]   # [] turns layout translation off
langmap = ""                   # extra Vim-style pairs, e.g. "оj,лk"

[telemetry]
enabled = true
```

The default theme is `gruvbox-baby`. `review-classic` is the other built-in
theme, and all of bat's themes (Dracula, Nord, Solarized, Catppuccin, ...) are
available as well. `:colorscheme` with Tab completion switches themes for the
current session.

## Telemetry

prok appends timings of startup and code navigation to
`$XDG_STATE_HOME/review/telemetry.jsonl`, to help with performance work.
It contains only durations and counts, never paths, names or arguments.
Nothing leaves your machine, because prok has no network code. The file is
rotated at 5 MiB. Turn it off with `[telemetry] enabled = false`.

## Development

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

`cargo test` includes a PTY test that drives the real binary in a terminal.
Point `REVIEW_BINARY` at an installed binary to test that one instead.

## License

MIT
