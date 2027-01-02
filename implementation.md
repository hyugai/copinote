# Copinote Implementation Reference

> Derived from `plan.md` (not modified). Compact current-state reference reflecting the implemented architecture and behavior.

---

## 1. Architecture & Key Decisions

| Area | Current Implementation |
|---|---|
| **Tech Stack** | Rust (edition 2024) + `ratatui` `0.29` + `crossterm` `0.28` |
| **PDF Rendering** | Poppler CLI (`pdfinfo`, `pdftoppm -aa yes -aaVector yes`, `pdftotext -bbox-layout`, `pdftohtml -xml`) behind `PdfBackend` trait |
| **Embedded Annotations** | Pure-Rust `lopdf` `0.48` (`default-features = false`, no `rayon` thread pool) — `/Underline`, `/Highlight`, `/Squiggly`, heuristic horizontal `/Line` & `/Ink`, `/StrikeOut`, `/Text`, `/FreeText`, inherited `/Rotate`, empty-password decrypt |
| **Terminal Images** | `icy_sixel` `0.1.3` (dither-free adaptive 256-color Sixel, `Quality::LOW`, mild `unsharpen(0.6, 8)`) + `ratatui-image` `4` fallback (Kitty / iTerm2 / Halfblocks); defaults to `sixel` |
| **Cell Sizing & `tmux`** | `Picker::from_query_stdio()` with `crossterm::terminal::window_size()` fallback; raw Sixel default in `tmux` (6-px band clamped, `P2=0` opaque); optional `COPINOTE_TMUX_PASSTHROUGH=1` |
| **Storage Root** | `$XDG_HOME/copinote` → `$XDG_DATA_HOME/copinote` → `~/.local/share/copinote` (fallback: repo-local `.copinote/` in dev/tests) |
| **Metadata Formats** | `TOML` (`project.toml`, `dom.toml`), `JSON` (`annotations.json`, `.cache/outline.json`, `.cache/bboxes/page-{n}.json`), Markdown (`chapters/*.md`, `notes/*.md`) |
| **Remote Sync** | Optional Google Drive REST v3 + OAuth 2.0 PKCE (`ureq` `2`, `base64` `0.21`), non-blocking `AutoSyncWorker` syncing `projects/` (skipping `.cache/`) |
| **Binary Install** | `~/.local/bin/copinote` (copied `6.2 MB` stripped release binary; safe across `cargo clean`) |

### Environment Overrides

- `COPINOTE_IMAGE_PROTOCOL`: `sixel` *(default)* | `kitty` | `iterm2` | `halfblocks`
- `COPINOTE_FONT_SIZE`: `WxH` pixel cell dimensions
- `COPINOTE_TMUX_PASSTHROUGH`: `1|true|yes|on` to wrap Sixel in `\x1bPtmux;`
- `COPINOTE_GDRIVE_CLIENT_ID` / `COPINOTE_GDRIVE_CLIENT_SECRET`: override `[gdrive]` in `$XDG_HOME/copinote/config.toml`
- `COPINOTE_REPO_DIR`: override source repository root for `copinote update` (defaults to compile-time `CARGO_MANIFEST_DIR`)

---

## 2. Dependencies (`Cargo.toml`)

`anyhow`, `base64`, `chrono`, `crossterm`, `hex`, `icy_sixel`, `image` (`png` only), `lopdf` (`default-features = false`), `quick-xml`, `ratatui`, `ratatui-image` (`crossterm` only), `serde`, `serde_json`, `sha2`, `tempfile`, `thiserror`, `toml`, `ureq` (`json`), `uuid` (`v4`).

Build profiles: `[profile.dev] debug = "line-tables-only"`, `[profile.release] opt-level = 3, lto = "thin", codegen-units = 1, strip = "symbols"`.

---

## 3. Module Layout

```text
src/
├── main.rs            # CLI (login/logout/sync/clean/update/TUI), Picker/protocol setup, event coalescing, cursor shapes, overlay Sixel repaint
├── app.rs             # App state, Mode/Focus enums, key dispatch, PdfPrefetchWorker, Focus Mode & floating browser, auto-parse/refresh
├── config.rs          # Config::from_xdg() / from_env_values() / for_repo_root()
├── editor.rs          # ProjectEditor, DomEditor, ChapterEditor (Vim motions/visual/search/undo-less dd/dw/D), PdfAnnotateState
├── error.rs           # AppError, StorageError, PdfError
├── lib.rs             # Crate exports for integration tests
├── picker.rs          # FilePicker trait & SystemFilePicker (kdialog → zenity → dolphin/xdg-open)
├── update.rs          # Bare `copinote update` (clean-tree guard, git pull --ff-only, release build, atomic install, cargo clean)
├── command/
│   ├── mod.rs         # COMMAND_SPECS, suggest_commands (longest-first), autocomplete_candidate, parser
│   └── handlers.rs    # Slash command execution & ex commands (:w, :q, :q!, :wq)
├── domain/
│   ├── mod.rs
│   ├── project.rs     # Project manifest
│   ├── dom.rs         # DOM manifest (chapters order, pdf_sha256, page_count)
│   ├── chapter.rs     # Plain <slug>.md chapters, underline-only formatting, legacy link stripping
│   ├── note.rs        # Nested standalone notes
│   └── annotation.rs  # Underline, normalized [0.0, 1.0] Rect, AnnotationsFile
├── storage/
│   ├── mod.rs
│   ├── fs.rs          # Atomic write (temp + rename) & slug/path helpers
│   └── repo.rs        # CRUD, legacy chapter migration, sync_dom_pdf_from_source, reference checks
├── pdf/
│   ├── mod.rs         # PdfBackend trait, OutlineEntry, AnnotationScanReport, RenderedPageImage
│   ├── poppler.rs     # pdfinfo, atomic pdftoppm (-singlefile temp + rename), pdftotext, pdftohtml outline
│   ├── annotations.rs # lopdf embedded annotation extraction & heuristics
│   ├── cache.rs       # DEFAULT_RENDER_DPI=200, 50 MB per-DOM PNG eviction, .cache/ PNGs, outline.json, lazy per-page bboxes/page-{n}.json
│   ├── overlay.rs     # Zero-copy apply_underlines_into() & red underline compositing
│   └── sixel.rs       # FastSixel (icy_sixel, CatmullRom + unsharpen, 6-px band clamp)
├── remote/
│   ├── mod.rs         # RemoteStorage trait, SyncStatus, should_sync_rel_path
│   ├── oauth.rs       # PKCE S256 loopback OAuth, credential prompt, 0600 token/config writes
│   ├── gdrive.rs      # Drive v3 client (description path encoding, cached IDs, 429/5xx retry)
│   └── sync.rs        # Bidirectional reconcile_once (.conflict.md backups) & AutoSyncWorker
└── ui/
    ├── mod.rs         # Root 3-row layout (workspace / status bar / Command box), 40/60 split, Focus Mode
    ├── browser.rs     # Project → PDF → Chapter / Note tree, relative gutter, Nerd Font icons, anchored floating chapter browser
    ├── pdf_view.rs    # Fit-Width image & text fallback renderer
    ├── editor.rs      # Right-panel forms & display-width soft-wrapping Chapter/Note Vim editor (full wrapped-line bottom scroll, search highlight, Live Note row highlight)
    ├── right_panel.rs # Right-panel view router
    ├── command_bar.rs # Status bar badges, remote [Local]/[Syncing]/[GDrive] indicator, persistent Command/Ex box & inline ConfirmDelete
    └── confirm.rs     # Help & ConfirmQuit modals
```

---

## 4. Storage Layout

```text
<storage-root>/
├── config.toml                     # Optional [gdrive] credentials (0600)
├── gdrive_token.json               # OAuth tokens (0600)
└── projects/<project-slug>/
    ├── project.toml
    ├── notes/
    │   ├── <note-slug>.md
    │   └── <note-slug>/<child>.md  # Recursive nested notes
    └── doms/<dom-slug>/
        ├── dom.toml                # title, source_path, pdf_sha256, page_count, chapters[]
        ├── document.pdf            # Managed read-only copy
        ├── annotations.json        # Sidecar source of truth (normalized [0.0, 1.0] rects, default color: "red")
        ├── chapters/<slug>.md      # Underline-only (> quote), YAML `page: <N>` frontmatter
        └── .cache/                 # Excluded from remote sync
            ├── page-<n>-200.png    # Atomic temp + rename renders
            ├── outline.json        # Cached bookmarks (Part containers unwrapped, front/back-matter filtered)
            └── bboxes/page-<n>.json # Lazy per-page pdftotext -bbox-layout cache (~32 KB avg)
```

- Legacy chapter names (`NN-<slug>.md`, `c<n>.<slug>.md`) auto-migrate to `<slug>.md` on load.
- Legacy `> — [p.<n>](copinote://ul/<id>)` / `> - [p.<n>](copinote://ul/<id>)` lines are stripped automatically on `/open` and `/refresh` while keeping quotes intact.

---

## 5. Performance & RAM Design

- **Fit-Width only** (`50%..=250%` zoom in `25%` steps) with cached slice cropping (`last_slice_key`).
- **Bounded caches:** `PDF_PROTOCOL_CACHE_CAP = 4` LRU encoded frames in RAM; `DEFAULT_MAX_DOM_PNG_CACHE_BYTES = 50 MB` automatic oldest-first eviction for `.cache/page-*.png` on disk (skipping the active page, preserving `outline.json` and `bboxes/`).
- **Idle & post-scan RAM release:** Drops `composited_image` after `30s` of inactivity in read-only mode (and on closing Focus Mode), calling glibc `malloc_trim(0)` (`pdf::trim_heap()`) on Linux after `lopdf` annotation scans, idle image release, and closing Focus Mode.
- **No `rayon` thread pool:** `lopdf` uses `default-features = false`, avoiding 12 idle worker threads and extra glibc malloc arenas.
- **Background worker:** Single `PdfPrefetchWorker` thread with `Condvar` queue and in-flight deduplication pre-renders and pre-encodes adjacent pages.
- **Atomic PNG writes & self-heal:** `pdftoppm` renders to a unique sibling temp stem and atomically renames onto `out_png`; corrupt cached PNGs are deleted and re-rendered once.
- **Lazy bboxes:** Image mode skips `bboxes` entirely (`current_bboxes: None`); loads a single page only in `Text` mode, `Annotate` mode, or `Halfblocks` fallback check, and drops it on page change/exit.
- **Rendering loop:** Key-event coalescing (`event::poll(Duration::ZERO)`), dirty-only redraws, cached status-bar breadcrumb (`cached_breadcrumb`), and `terminal.clear()` on overlay close to force Sixel/Kitty repaint.
- **Measured footprint:** Stripped release binary `6.2 MB`, source+tests `~720 KB`, typical runtime RAM tens of MB (`~15–16 MB` decoded image while active, dropped when idle, `<=4` encoded frames).

---

## 6. UI, Modes & Keybindings

### Layout
- **Default:** Full-width Browser (`Project → PDF → Chapters`, `Project → Notes`; intermediate DOM row hidden). Right panel is `Hidden` until `/open` or `/edit`.
- **Open PDF (Focus Mode):** `40%` left column filled 100% by `Live Note` (read-only `NORMAL` with `DarkGray` active line, or in-place Vim editor `[VIM NORMAL]`/`[VIM INSERT]` when `/edit` is run) / `60%` right column PDF viewer (stays open while editing).
- **Status bar:** Mode badge + remote sync badge (`[Local]`/`[Syncing]`/`[GDrive]`, bold green when synced) + cached breadcrumb + dirty/pending indicators + errors/hints.
- **Persistent bottom `Command` box:** Editable white `/` command input with ghost-text autocomplete (`Tab` / `Enter`), `:` ex-command input, and inline red `ConfirmDelete`.

### Core Keybindings

| Context | Keys | Action |
|---|---|---|
| **Browser Normal** | `j`/`k` (counts), `gg`/`G` | Move cursor |
| **Browser Normal** | `Enter` / `l` / `h` | `Enter` toggles Project/PDF (on Chapter enters Focus Mode on PDF+Live Note); `l` expands; `h` collapses/parent |
| **Browser Normal** | `v` / `Ctrl+q`, `d`/`x`, `dd` | Visual / Visual Block select, delete selected range or current row |
| **Browser Normal** | `ff` | Global fuzzy search across projects, PDFs, chapters, notes (auto-expands parents) |
| **Browser Normal** | `/` / `:` / `q` | Command mode / Ex mode / **Quit app** (prompts if dirty) |
| **Focus Mode (`Live Note` ↔ `PDF`)** | `Tab` | Toggle strictly `LiveNote ↔ RightPanel` |
| **Focus Mode** | `ff` | Open column-aware fuzzy chapter Browser anchored inside left column (`LiveNote`: swaps only Live Note; `RightPanel`: jumps PDF + Live Note; `Esc` restores target column) |
| **Focus Mode** | `q` | Exit Focus Mode back to full Browser (sole exit key; `Esc` only clears pending keys or closes `ff` popup) |
| **PDF Read-Only** | `j`/`k` (counts), `Up`/`Down`, `+`/`-`, `t`, `i` | Scroll (backward jump lands at bottom of prev page), prev/next page, zoom, Image/Text toggle, enter PDF `INSERT` (annotate) mode |
| **PDF Annotate (`INSERT`)** | `h`/`j`/`k`/`l`, `w`/`b`, `gg`/`<n>G`/`G`/`$`, `v`, `u`, `d`, `c`, `Esc`, `:w`/`:q`/`:q!`/`:wq` | Move span cursor on current page (kept in viewport), visual select, underline (staged, red), undo overlapping in visual mode, cite to chapter; `Esc` only cancels visual, `Tab` and `q` blocked; only `:q`/`:q!`/`:wq` exit back to read-only PDF in Focus Mode |
| **Chapter/Note `/edit`** | `i`/`a`/`o`, `w`/`b`, `gg`/`<n>G`/`G`/`$`, `v`/`Ctrl+q`, `dd`/`dw`/`D`, `y`/`p`/`P` | Vim editing, soft-wrapped quotes, relative gutter |
| **Chapter/Note `/edit`** | `f`/`F` (`n`/`N`), `/` | Inline search (yellow highlight) / global note-content search (jumps to matching line) |
| **Editors & PDF** | `:w` / `:q` / `:q!` / `:wq` | Save / close / discard / save & close (sole exit from Focus Mode note or PDF editing; `Tab` and `Esc` do not exit editing; stays in Focus Mode) |

*(Note: App exit is restricted strictly to `q` in Browser Normal mode; `Ctrl+C`, Visual-mode `q`, Focus Mode `q`, and standalone `:q` do not quit the app.)*

---

## 7. Commands

| Slash / CLI Command | Behavior |
|---|---|
| `/project <name>` | Create project under `<storage-root>/projects/<slug>/` |
| `/note <title>` | Create standalone or nested note under selected project/note |
| `/pdf [start-dir]` | Open external picker, import PDF into DOM + auto-parse outline chapters (does not open right panel) |
| `/open [pdf-path]` | Open selected PDF (or import & open path) in Focus Mode; auto-parse chapters & import embedded annotations |
| `/refresh` | Sync `source_path` → `document.pdf` if SHA-256 changed, clear stale PNGs, re-import embedded annotations idempotently, report unhandled subtypes/warnings |
| `/edit` | Edit selected Note/Chapter in Vim editor (stays in left column during Focus Mode so PDF remains open on right; running `/edit` from `Live Note` edits the displayed note), or enter PDF annotate mode (auto-opens closed PDF; focus-aware when PDF viewer is focused) |
| `/chapter <title>` | Add numbered/slug chapter note to selected PDF |
| `/del` | Inline confirmation delete (with reference warning/cascade) |
| `/help` | Toggle keybindings & command help modal |
| `copinote login\|logout\|sync\|clean\|update` | CLI Google Drive OAuth PKCE setup, manual sync, remove regeneratable `.cache/page-*.png` files, and self-update (`git pull --ff-only` → release build → atomic install → `cargo clean`; stops on uncommitted changes) |

---

## 8. Tests & Verification

7 integration test suites in `tests/` (**69 passed, 0 failed, 0 warnings**):
- `annotation_tests.rs` (10) — coords, annotate/visual/undo, `gg`/`<n>G`/`G`/`$` motions, `/edit` routing, viewport cursor retention, Live Note read-only
- `command_tests.rs` (10) — slash parsing, `/refresh`, ex commands, `q` exit rules, edit exit re-attach, `copinote update` helpers
- `navigation_tests.rs` (5) — tree toggle, Focus Mode `Tab`, column-aware `ff`
- `pdf_poppler_tests.rs` (17) — bbox XML, lazy cache/migration, PNG eviction & `clean`, Sixel encoding, atomic PNG/corrupt heal, backward bottom jump, `lopdf` annotations & `/refresh`, Part unwrapping, legacy link stripping
- `remote_tests.rs` (5) — PKCE, `0600` credentials/token, Drive metadata/retry, offline fallback, `.conflict.md`
- `storage_tests.rs` (8) — XDG resolution, CRUD, atomic writes, nested notes, chapter migration, underline refs
- `ui_tests.rs` (15) — layout, gutter, fuzzy search, anchored floating browser, Focus Mode left-column editing, soft wrap & full last-line scroll, `dd`/`dw`/`D`, inline `f`/`F` & global `/` search, Focus Mode `Ctrl-F` full-PDF fuzzy search, chapter save points, remote sync badge

### Focus Mode `Ctrl-F` Fuzzy Content Search & Chapter Save Points

- **Full-PDF fuzzy content search (`Ctrl-F` in Focus Mode — `src/pdf/cache.rs`, `src/app.rs`, `src/ui/command_bar.rs`):**
  - Added `get_or_extract_all_page_bboxes()` in `src/pdf/cache.rs` to lazily read or extract all per-page text layouts sorted by page number.
  - Added `PdfViewerState::search_index`, `FuzzyMatch::matched_page`, `App::{focus_content_search, search_return_focus}`, `ensure_pdf_search_index()`, `open_focus_content_search()`, and `focus_pdf_content_matches()`.
  - Pressing `Ctrl-F` in Focus Mode (from `Live Note`, PDF viewer, or left-column edit Normal mode) opens `Mode::FuzzySearch` with ` SEARCH ` badge and `PDF Content Search` prompt, fuzzy-searching both all chapter notes of the opened PDF and all indexed PDF page text lines (`p.<page>` / `:<line>` + snippet).
  - `Enter` records the current chapter save point and jumps straight to the matched chapter note line or PDF page; `Esc` cancels and restores focus to the launching pane.
- **Chapter save points (`src/domain/dom.rs`, `src/domain/mod.rs`, `src/app.rs`):**
  - Added backwards-compatible `ChapterSavePoint { page, scroll_px, text_scroll, note_row }` and `Dom::chapter_save_points` (`BTreeMap`, `#[serde(default)]`) in `dom.toml` with automatic cleanup in `Dom::remove_chapter_ref()`.
  - Added `App::record_current_chapter_save_point()` (writes only when changed) called on chapter switch, floating browser note/chapter switch, DOM switch, Focus Mode exit / close, `:w` saves, and `request_quit()`.
  - Added `App::apply_chapter_save_point()` and wired restoration into `open_chapter_in_pdf()`, `open_dom_pdf()`, and floating browser note switching.
- **Tests:** Added `chapter_save_points_round_trip_and_cleanup_on_delete` (`tests/storage_tests.rs`) and `focus_mode_ctrl_f_fuzzy_searches_entire_pdf_and_restores_chapter_save_points` (`tests/ui_tests.rs`).

### `/edit` Command With `i` Alias

- Restored `Command::Edit` / `/edit` in `src/command/mod.rs` (`COMMAND_SPECS`, `Command`, `parse_command`) and `src/command/handlers.rs`.
- Kept `KeyCode::Char('i')` wired as an alias in `handle_normal_key()` (`Focus::Browser`), `handle_live_note_key()`, and read-only PDF viewer (`src/app.rs`) to call `edit_selected_entity()` (effective for notes, chapters, and PDFs; rejects projects/DOMs).
- Updated UI hints and help text in `src/ui/command_bar.rs` and `src/ui/confirm.rs` to show both `/edit` and `i`.
- Updated `tests/command_tests.rs` to verify `parse_command("/edit") == Ok(Command::Edit)` while keeping `i` coverage across `tests/annotation_tests.rs`, `tests/command_tests.rs`, and `tests/ui_tests.rs`.

### Prevent Exiting Browser Note Edit From Entering Focus Mode

- Gated the Focus Mode / `Live Note` restore branch in `App::force_close_right_panel()` (`src/app.rs`) on `was_focus_mode` (`self.is_focus_mode()`).
- Exiting a note or chapter edited from the **left Browser** (`RightPanelView::Edit`) now closes cleanly back to `RightPanelView::Hidden` and `Focus::Browser` instead of jumping into Focus Mode; exiting an editor launched *inside* Focus Mode continues returning to read-only `Live Note`.
- Updated `exiting_note_or_chapter_edit_restores_last_opened_chapter_or_attached_pdf` in `tests/command_tests.rs`.

### Nested Projects (`/project <parent>/<child>`) & Inline Hint Suggestion

- **Domain & storage (`src/domain/project.rs`, `src/storage/repo.rs`):**
  - Added backwards-compatible `#[serde(default, skip_serializing_if = "Option::is_none")] pub parent: Option<String>` and `Project::new_with_parent()` (flat on disk for short Google Drive paths).
  - Added `create_project_under()`, `list_child_projects()`, and cycle-safe `descendant_project_slugs()`.
  - Updated `update_project()` to propagate renamed parent slugs to direct children, and `delete_project()` to cascade-delete descendant projects.
- **Commands & inline hint (`src/command/mod.rs`, `src/command/handlers.rs`, `src/app.rs`, `src/ui/command_bar.rs`):**
  - Updated `/project` to accept `<name>` (root) or `<parent>/<child>` (arbitrary depth, validating ancestor chain and rejecting empty segments).
  - Added `App::{command_hint_idx, project_inline_hint_candidates()}` and inline ghost-text hints in `render_command_box()`: `Tab` cycles parent candidates (`alpha/`, `beta/`, …) and `Enter` approves the highlighted candidate (inserting `/project <candidate>`) before executing on the final `Enter`.
- **Browser tree & navigation (`src/app.rs`):**
  - Updated `reload_tree()` (`push_project_nodes()`), `collapse_current()` (`h` jumps from collapsed child project to its parent), and `expand_project_ancestors()`.
- **Tests:** Added `nested_projects_crud_rename_propagation_and_cascade_delete` (`tests/storage_tests.rs`), `project_command_supports_root_and_nested_paths_and_rejects_invalid_paths` (`tests/command_tests.rs`), `nested_projects_render_recursively_and_h_jumps_to_parent_project` (`tests/navigation_tests.rs`), and `project_command_inline_hint_tab_switches_and_enter_approves` (`tests/ui_tests.rs`).

### `/project` Parent Popup & Case-/Space-Insensitive Inline Hints

- Added `App::project_inline_hint_entries()` (`src/app.rs`) matching slug prefix, slugified input, and case-insensitive display name (handling leading whitespace with `trim_start()`).
- Updated `render_suggestions_popup()` (`src/ui/command_bar.rs`) to display a `Projects (Tab: cycle | Enter: pick)` popup listing matching parent projects (`> <slug>/  <Name>`) while typing `/project <arg>`.
- Added `case_insensitive_suffix()` in `src/ui/command_bar.rs` with higher-contrast `Color::Gray` passive hints and bold `Color::Cyan` active hints (showing `-> <slug>/<child>` when typing by display name with spaces).
- Extended `project_command_inline_hint_tab_switches_and_enter_approves` in `tests/ui_tests.rs`.

### Minimalist `/project` Popup, No Placeholders & `Shift-Tab` Cycling

- Minimalized the `Projects` popup in `render_suggestions_popup()` (`src/ui/command_bar.rs`): title `" Projects "`, compact width fitted to the longest slug path, and slug-only rows (`> <slug>/`).
- Removed all placeholder text (`<name>`, `<parent>/<child>`, `<child>`, `(Tab: cycle)`) from `render_command_box()` so inline suggestions show only the matching name suffix (or ` -> <slug>/`).
- Added `KeyCode::BackTab` (`Shift-Tab`) reverse cycling in `handle_command_key()` (`src/app.rs`).
- Updated `project_command_inline_hint_tab_switches_and_enter_approves` in `tests/ui_tests.rs`.

### Remove Placeholders From `Commands` Popup

- Stripped `<...>` / `[...]` placeholders from `COMMAND_SPECS` (`src/command/mod.rs`) so the `Commands` popup lists bare command names (`/project`, `/note`, `/pdf`, `/open`, `/chapter`, etc.) with compact column width (`/{usage:<10}` in `src/ui/command_bar.rs`).
- Updated `command_takes_args()` (`src/command/mod.rs`) and `Tab` command completion (`src/app.rs`) to match argument-taking commands explicitly instead of checking `usage.contains(' ')`.

### `/project` `Tab`/`Shift-Tab` Cycle From Item 1

- Highlighted item 1 (`idx = 0`) by default in the `Projects` popup (`src/ui/command_bar.rs`).
- Updated `Tab` and `Shift-Tab` (`BackTab`) in `handle_command_key()` (`src/app.rs`) to cycle from `command_hint_idx.unwrap_or(0)` instead of `None` so the first `Tab` moves straight from item 1 to item 2.
- Updated `project_command_inline_hint_tab_switches_and_enter_approves` in `tests/ui_tests.rs`.

### `/project` `Enter` Approves Default-Highlighted Suggestion

- Updated `handle_command_key()` (`KeyCode::Enter` in `src/app.rs`) so pressing `Enter` on `/project <arg>` when candidates are non-empty approves `candidates[command_hint_idx.unwrap_or(0)]` directly—matching the default-highlighted row in the `Projects` popup even before pressing `Tab`/`Shift-Tab`.
- Extended `project_command_inline_hint_tab_switches_and_enter_approves` in `tests/ui_tests.rs` to verify immediate `Enter` approval of item 1 (`alpha/`).

### Plan Sync: Fallback `main`, Visual `x`, `Ctrl-F` `n`/`N`, Exit Sync, `/note` Suggestions, `$EDITOR`, Rendered Live Note & Update Popup

- **Fallback PDF chapter named `main` (`src/app.rs`):** Updated `ensure_dom_chapters()` to create `chapters/main.md` (`# main`) instead of using `dom.title` when a PDF has no outline bookmarks and no chapters exist yet.
- **PDF Visual mode `x` replaces `d` (`src/app.rs`, `src/ui/command_bar.rs`):** Replaced `KeyCode::Char('d')` with `KeyCode::Char('x')` in `handle_pdf_annotate_key()` for `remove_underlines_in_selection()`, and updated the annotate status-bar hint from `d: undo` to `x: rm`.
- **Focus Mode `Ctrl-F` iterate with `n` / `N` (`src/app.rs`):** Persisted `last_focus_search_matches`, `last_focus_search_idx`, and `last_focus_search_query` on `App`; extracted `jump_to_focus_search_match()` and added `step_focus_search_match(forward)` bound to `n`/`N` (wrapping) in both read-only PDF viewer and `Live Note`. Cleared search state when closing Focus Mode.
- **Background sync on app exit (`src/main.rs`):** When Google Drive sync was enabled at startup, spawns a detached `<current_exe> sync` process with null stdio after terminal restoration on clean TUI exit.
- **1-level-at-a-time inline suggestions & popup for `/project` and `/note` (`src/app.rs`, `src/ui/command_bar.rs`):** Generalized `project_inline_hint_*` to `create_command_arg()` / `create_inline_hint_entries()` / `create_inline_hint_candidates()` so `/note ` suggests root projects first, then 1-level child projects + top-level notes, then nested child notes (`Target` popup, `Tab`/`Shift-Tab` cycling from item 1, `Enter` confirm). Updated `App::create_note()` to resolve explicit slash-separated paths (`<project>/[.../<parent>/]<title>`) while preserving title-only fallback for the currently selected project/note.
- **External editor (`$EDITOR`, fallback `vim`) replacing built-in note editing (`src/app.rs`, `src/main.rs`):** Added `ExternalEditRequest`, `App::pending_external_edit`, and `App::finish_external_edit()`. Calling `/edit` or `i` on a note/chapter (from Browser, `Live Note`, or global `/` search) suspends Ratatui, launches `$EDITOR` (default `vim`, passing `+<line>` for `vim`/`nvim`/`vi`/`view`/`nano`), restores the terminal, reloads `live_note` and tree, records save point in Focus Mode, and triggers auto-sync. PDF viewer `/edit` / `i` continues entering in-TUI PDF annotate mode.
- **Rendered Markdown in Focus Mode `Live Note` (`src/ui/editor.rs`):** Added `parse_inline_markdown()`, `render_markdown_line_runs()`, and word-boundary `wrap_styled_runs()` for read-only `Live Note` (colored bold headings, cyan-barred italic blockquotes, cyan `• ` bullets, horizontal rules, inline `` `code` ``, `**bold**`, `*italic*`, underlined `[links](url)`), preserving relative line numbers, full-width `DarkGray` selected-line highlight, and 1-to-1 line mapping.
- **Update notification popup (`src/update.rs`, `src/app.rs`, `src/main.rs`, `src/ui/confirm.rs`, `src/ui/mod.rs`):** Added `UpdateNotice`, non-blocking `check_for_updates()` (`GIT_TERMINAL_PROMPT=0`, HTTP low-speed timeout, silent on offline/errors), `spawn_update_check()`, `App::poll_update_notice()`, and a compact top-right `" Update Available "` popup (dismissible with `Esc`).
- **Tests:** Updated affected tests across `tests/{annotation_tests,command_tests,navigation_tests,pdf_poppler_tests,ui_tests}.rs` and added `note_command_suggests_one_level_at_a_time_and_creates_nested_note`, `focus_mode_ctrl_f_n_and_shift_n_iterate_matches`, and `live_note_renders_styled_markdown_and_update_notice_popup_dismisses`.

### `/pdf` Project Suggestions & `/note` For Selected PDF

- **`/pdf ` 1-level-at-a-time inline suggestions & target project routing (`src/app.rs`):**
  - Added `create_command_prefix_and_arg()` so `/project `, `/pdf `, and `/note ` all share the minimalist inline suggestion & popup flow (`Tab`/`Shift-Tab` cycling from item 1, `Enter` confirming the candidate with the proper command prefix).
  - Added `resolve_project_path()` and `import_pdf_to_project()`; updated `pick_and_open_pdf()` so `/pdf <project-path>` imports the picked PDF into that target project (root or nested), while keeping filesystem `start_dir` behavior when the argument is an existing directory on disk.
- **`/note` on PDFs, DOMs, and chapters (`src/app.rs`):**
  - Added `create_chapter_for_note()` (creates `chapters/<slug>.md`, rejects duplicate filenames without overwriting, expands project + PDF, selects the new note, triggers auto-sync).
  - Updated `create_note()` so title-only `/note <title>` works when a `Pdf`, `Dom`, or `Chapter` is selected (or while in Focus Mode), and slash paths `/note <project>/<pdf>/<title>` resolve PDFs alongside standalone/nested notes.
  - Updated `create_inline_hint_entries()` so `/note <project>/` lists PDFs in 1-level-at-a-time suggestions (prioritizing the currently selected PDF) and stops descending inside `<project>/<pdf>/`.
- **Tests:** Added `note_command_creates_notes_for_selected_pdf_chapter_and_pdf_path` and `pdf_command_accepts_target_project_path` (`tests/command_tests.rs`), and `pdf_and_note_commands_suggest_one_level_projects_and_pdfs` (`tests/ui_tests.rs`).

### `copinote auth` Credential Replacement & Re-Login

- **`src/remote/oauth.rs`:**
  - Extracted loopback PKCE browser sign-in into `login_with_credentials()`.
  - Added `replace_credentials_and_logout()` (deletes `gdrive_token.json` and `.sync_state.json`, then atomically writes the new `[gdrive]` credentials to `config.toml` with `0600` permissions while preserving unrelated keys).
  - Added `reauth_interactive()` (prompts for new credentials first so aborting/empty input leaves the old session untouched, warns if `COPINOTE_GDRIVE_CLIENT_ID` env override is set, logs out, saves new credentials, and signs back in via the browser).
- **`src/main.rs`:** Added `copinote auth` subcommand (rejecting extra arguments, running initial `reconcile_once()` after sign-in with local fallback warning) and updated the unknown-subcommand message.
- **Tests:** Added `replace_credentials_and_logout_clears_session_and_preserves_config` in `tests/remote_tests.rs`.

### `install.sh` Script

- Added executable [install.sh](file:///home/cookies/repos/copinote/install.sh): pulls `--ff-only` when the working tree is clean (skips pull if dirty so local edits can be installed), runs `cargo build --release`, atomically installs to `${COPINOTE_INSTALL_DIR:-$HOME/.local/bin}/copinote` (`0755`, temp + `mv`), runs `cargo clean`, and notes if the install directory is missing from `PATH`.

### Deep PDF Outline Parsing as Nested Separate Notes

- **`src/domain/chapter.rs`:**
  - Kept `Chapter::new_structured()` generating clean underline-only notes (`---\npage: <N>\n---\n\n# <Title>\n` + underlines assigned to that section) without duplicating nested subsections inside the parent file.
  - Added `chapter_child_dir_rel()` and `parent_chapter_rel()`.
- **`src/storage/repo.rs`:**
  - Added `create_structured_chapter_at_rel()` to write nested outline notes (e.g. `chapters/intro/background.md`, `chapters/intro/background/history.md`), each with its own `page: <N>` frontmatter logical link.
  - Updated `delete_chapter()` to cascade-remove nested child directories and their `dom.chapters` manifest entries.
- **`src/app.rs` & `src/ui/browser.rs`:**
  - Broadened `is_part_container()` to unwrap `Volume`, `Unit`, `Book`, and `Module` container nodes (in addition to `Part`) when they have children.
  - Updated `ensure_dom_chapters()` to flatten recursive outlines into separate nested note files, deduplicating by full relative slug path (`chapter_rel_slug()`) and assigning each underline to the single deepest/latest matching section with `page <= ul.page`.
  - Added `expanded_chapters` and recursive `push_chapter_nodes()` (with `l`/`h` expand/collapse/parent navigation, `select_chapter()` ancestor expansion, delete cleanup, and nested indentation in the `ff` floating browser).
- **Tests:** Updated `auto_parse_chapters_with_sections_subsections_and_paragraphs` and `deep_outline_creates_nested_separate_notes_with_unique_slugs_and_unwraps_containers` (`tests/pdf_poppler_tests.rs`), and added `nested_chapter_notes_expand_collapse_and_jump_to_parent` (`tests/navigation_tests.rs`) and `delete_chapter_cascades_nested_child_notes` (`tests/storage_tests.rs`).

### Unified Context-Adapted Fuzzy Finder (`ff`, `Ctrl-F` Removed)

- **`src/app.rs`:**
  - Added `open_fuzzy_finder()` and routed `ff` in both `handle_normal_key()` and `handle_live_note_key()` through it:
    - `Browser` → global entity fuzzy search (`Mode::FuzzySearch`).
    - `LiveNote` (`note`) → floating fuzzy finder scoped to notes under the same PDF (switching only the left `Live Note`, leaving the PDF page unchanged).
    - `RightPanel` (`pdf`) → global PDF content search across all chapter notes and indexed PDF pages (`n`/`N` iterate matches).
  - Removed the `Ctrl-F` keybinding.
- **`src/ui/command_bar.rs`:** Updated Focus Mode hints (`Live Note`: `ff: notes`; PDF viewer: `ff: search  n/N: next/prev`).
- **Tests:** Updated `tests/navigation_tests.rs` and `tests/ui_tests.rs` (including verifying `Ctrl-F` is no longer bound).

### `/details`, Remove Focus Mode & `i` Alias, Embedded `$EDITOR` Inside Right Panel

- **Renamed `/open` → `/details` (`src/command/mod.rs`, `src/command/handlers.rs`, `src/app.rs`):**
  - Replaced `Command::Open` with `Command::Details` (`/details`).
  - `/details` on a PDF (or path) opens the PDF viewer in the **right panel** while leaving the left panel as `Browser` (or existing note).
  - `/details` on a standalone note opens the rendered Markdown note in the **left panel** (`open_note_in_left_panel()`).
  - `/details` on a chapter note opens the rendered note in the **left panel** and its PDF at the linked page in the **right panel** (`open_chapter_details()`).
- **Decoupled left & right panels (`src/app.rs`, `src/ui/mod.rs`, `src/ui/command_bar.rs`):**
  - Added `LeftPanelView { Browser, Note }` and `has_open_pdf()` / `is_note_in_left_panel()` / `close_left_note_panel()` so left and right panels operate independently (no monolithic Focus Mode).
  - `Tab` cycles between the visible left panel (`Browser` or `LiveNote`) and the right panel (`OpenDom` / `Edit`).
  - `Esc` / `q` close only the focused panel (`LiveNote` → `Browser`; right-panel PDF → `Hidden`), while `q` in `Browser` Normal mode quits the app.
- **Removed `/edit` `i` alias (`src/app.rs`, `src/ui/command_bar.rs`, `src/ui/confirm.rs`):**
  - Removed `KeyCode::Char('i')` triggers from `Browser`, `LiveNote`, and read-only PDF viewer; editing uses `/edit` only.
- **Embedded `$EDITOR` (default `vim`) inside the right panel (`Cargo.toml`, `src/pty_editor.rs`, `src/ui/right_panel.rs`, `src/main.rs`):**
  - Added cached offline crates `portable-pty = "0.9"` and `vt100 = "0.15"` (using `scrollback_len = 0` for minimal RAM).
  - Added `PtyEditor` spawning `$EDITOR` (default `vim`, passing `+<line>` for `vim`/`nvim`/`vi`/`view`/`nano`) inside a right-panel PTY, forwarding raw crossterm key events, resizing on terminal resize, rendering `vt100` cells/colors/cursor inside the bordered right panel, and reloading/syncing/restoring the previous right panel automatically on exit (with full-screen fallback if PTY launch fails).
- **Tests:** Updated `tests/{annotation_tests,command_tests,navigation_tests,pdf_poppler_tests,ui_tests}.rs` for `/details`, removed `i` alias, and independent left/right panels.
- **Keep Browser on left when opening PDF (`src/app.rs`):** Updated `open_dom_pdf()` and `open_chapter_in_pdf()` so opening a PDF (via `/open` on PDF or `Enter` on a chapter) leaves the left panel as `Browser` instead of opening the note.
- **Split Read into `/open` (PDF) and `/details` (note) (`src/command/mod.rs`, `src/command/handlers.rs`, `src/app.rs`, `src/ui/command_bar.rs`, `src/ui/confirm.rs`):**
  - Restored `Command::Open { path: Option<String> }` (`/open`) for PDFs → opens PDF viewer in the **right panel** without touching the left panel (rejects non-PDF selections).
  - Scoped `Command::Details` (`/details`, no args) to standalone notes and chapter notes → opens the rendered Markdown note in the **left panel** (`open_note_in_left_panel()` / `open_chapter_in_left_panel()`) without modifying the right panel (rejects PDFs/projects).
- **Note icons & stripped `.md` extension (`src/ui/browser.rs`, `src/app.rs`):**
  - Updated `EntityRef::Note` icons: `\u{e678}` (``) with nested notes, `\u{f24a}` (``) without nested notes.
  - Stripped `.md` suffix from note and chapter `display_name` in Browser tree (`push_note_nodes()`, `push_chapter_nodes()`) and floating fuzzy popup (`floating_pdf_chapter_nodes()`).

### Nested Chapter Ordering & `plan.md` Icons

- **`src/ui/browser.rs`:**
  - Updated `entity_icon_and_color()` to match `plan.md`'s icon spec via `chapter_level(rel_path)` (accurate in both main Browser and `ff` floating Browser, including during fuzzy search):
    - PDF open: `\u{ede2}` / closed: `\u{f02d}` (`Color::Magenta`)
    - Chapter (`level == 0`): `\u{f069f}`
    - Section (`level == 1`): `\u{f02e}` with sub-sections, `\u{f097}` without sub-sections
    - Sub-section (`level >= 2`): `\u{f060d}`
  - Added `format_tree_prefix()` using two spaces after every icon (`"{icon}  "`) in both main `Browser` and `ff` floating `Browser` so wide Nerd Font glyphs never crowd or misalign labels.
- **`src/app.rs`:**
  - Added `order_chapters_preorder()` returning `(rel_path, depth, has_children)` in recursive parent→child pre-order while preserving sibling order.
  - Updated `ensure_dom_chapters()` to reorder `dom.chapters` into outline/tree pre-order (fixing existing DOMs where nested sub-levels were appended after top-level chapters on re-parse, without modifying Markdown files).
  - Updated `floating_pdf_chapter_nodes()` to emit chapters via `order_chapters_preorder()` when `floating_query` is empty and preserve `expandable` flags during fuzzy filtering.
  - Updated `expand_or_open_current()` for `EntityRef::Chapter` to mirror `EntityRef::Note`: `Enter` toggles expand/collapse on chapters/sections with children, and opens the PDF in Focus Mode on leaf items (`l`/`Right` expands, `h`/`Left` collapses/parent).
- **Test:** Added `nested_chapters_keep_preorder_in_dom_toml_and_floating_browser_with_folder_icons` (`tests/pdf_poppler_tests.rs`) verifying pre-order, floating browser structure, and all 6 new icon glyphs.

### Part-Bounded Save Points

- **`src/app.rs`:**
  - Added `App::chapter_page_range()` computing each chapter/section/sub-section's inclusive `[start_page, end_page]` from `page:` frontmatter in pre-order (skipping descendants so parent chapters span their full range while sections/sub-sections stop before the next non-descendant part; returns `None` when a note has no `page:` frontmatter).
  - Updated `pdf_goto_page_with_pos()` to snapshot the active part's last in-range save point right before crossing outside `[start_page, end_page]`.
  - Guarded `record_current_chapter_save_point()` so out-of-range PDF pages (from scrolling past a boundary, `ff` content search jumps, or left-only `Live Note` switches) never overwrite a part's saved PDF page/scroll (preserving any existing valid PDF position and updating only `note_row`).
  - Guarded `open_chapter_in_pdf()` to ignore out-of-bounds stored save points in `dom.toml` and self-heal back to `start_page` with `scroll_px = 0`.
- **Test:** Added `save_points_stay_within_part_page_range_and_self_heal_out_of_bounds` (`tests/pdf_poppler_tests.rs`).

### Browser Normal & Visual Copy / Paste / Delete

- **Deep-copy storage helpers (`src/storage/repo.rs`):**
  - Added collision-free unique slug/path helpers (`-2`, `-3`, …) and snapshot-first recursive cloning (`copy_note`, `copy_chapter`, `copy_note_to_chapter`, `copy_chapter_to_note`, `copy_dom`, `copy_project`) using atomic writes and skipping rendered `.cache/` PNGs (safe against self-nesting loops).
- **Browser clipboard & placement prompt (`src/app.rs`):**
  - Added `Mode::ConfirmPaste`, `PastePlacement::{SameLevel, Nested}`, `PendingPaste`, `pending_y`, and `browser_clipboard`.
  - **Normal mode (`Focus::Browser`):** `yy` yanks the selected entity, `p` pastes clipboard items onto the cursor target, `dd` deletes (inline confirm).
  - **Visual / Visual-Block mode:** `y` yanks the selected range (deduplicating descendants when an ancestor is also selected), `p` pastes and exits Visual mode, `d`/`x` batch-deletes (inline confirm).
  - **Paste rules:**
    - Copied `Pdf`/`Dom` pasted onto `Project` or `Note` (or `Pdf`/`Chapter`) clones the PDF into that target's containing project.
    - Pasting `Note`/`Chapter` onto `Note`/`Chapter`, or `Project` onto `Project`, opens inline `Mode::ConfirmPaste` (`s`: same-level sibling, `n`: nested child, `Esc`: cancel).
    - Pasting `Note` onto `Project`/`Pdf` or `Chapter` onto `Project`/`Pdf` pastes directly without prompting and calls `trigger_auto_sync()`.
- **UI (`src/ui/command_bar.rs`, `src/ui/mod.rs`, `src/ui/confirm.rs`):** Added `PASTE` status badge, `[y]` pending indicator, inline `Paste Mode` prompt box, and updated Normal/Visual/Help keybinding hints.
- **Tests:** Added `copy_note_dom_chapter_and_project_deep_clones_with_unique_slugs` (`tests/storage_tests.rs`) and `browser_normal_and_visual_copy_paste_and_placement_prompt` (`tests/ui_tests.rs`).
