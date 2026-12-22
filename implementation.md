# Copinote Implementation Plan

> Derived from `plan.md` (not modified). Kept updated with implementation changes across phases.

---

## 1. Goals & Design Decisions

| Area | Decision |
|---|---|
| **Tech Stack** | Rust + `ratatui` + `crossterm` |
| **PDF Backend** | Poppler CLI (`pdftoppm`, `pdftotext -bbox-layout`, `pdfinfo`) behind a `PdfBackend` trait (swappable for `pdfium-render` later) |
| **Terminal Image Display** | `ratatui-image` (Kitty / Sixel / iTerm2 / half-blocks fallback) + `image` crate for compositing underline strokes |
| **Storage Root (Initial/Test)** | `repo-root/.copinote/` |
| **Metadata Format** | `TOML` for small hand-editable manifests (`project.toml`, `dom.toml`), `JSON` for `annotations.json` |
| **Command Mode Trigger** | Press `/` in Normal mode to focus bottom Command mode input component (with live command suggestions & `Tab` completion; style ready to match `copitask` once shared) |
| **Update Command (`/edit`)** | Universal, context-sensitive command operating on the currently selected entity in the **right panel** |
| **Delete Command (`/del`)** | Universal delete with confirmation prompt and cascade/reference checks |
| **Underline Persistence** | Sidecar `annotations.json` inside each DOM directory using normalized `[0.0, 1.0]` bounding boxes; PDF stays read-only |
| **Chapter Linking** | Clean Markdown (`chapters/*.md`) referencing underlines via `[p.<n>](copinote://ul/<id>)` |

---

## 2. Proposed Crate Dependencies

| Crate | Purpose |
|---|---|
| `ratatui` `0.29` | TUI framework and widgets (plus `TestBackend` for UI tests) |
| `crossterm` `0.28` | Terminal backend, raw mode, key/resize events |
| `ratatui-image` `4.2` | Image protocol negotiation and rendering of rasterized PDF pages |
| `image` `0.25` | Decode PNGs, clone RGBA buffers, draw underline overlays |
| `serde` / `serde_json` / `toml` `0.8` | Manifest and `annotations.json` serialization |
| `quick-xml` `0.37` | Parse `pdftotext -bbox-layout` XHTML output |
| `sha2` / `hex` | Compute `pdf_sha256` integrity hash |
| `uuid` (`v4`) | Stable unique IDs (`prj_<id>`, `dom_<id>`, `ul_<id>`) |
| `chrono` | ISO-8601 timestamps for metadata and annotations |
| `thiserror` / `anyhow` | Structured domain errors and app error propagation |
| `tempfile` | Crash-safe atomic file writes and isolated test fixtures |

*(No external regex crate needed: `copinote://ul/<id>` links are parsed directly in `src/domain/chapter.rs`.)*

*(Keep runtime dependency checks clean: on startup, probe `pdftoppm`, `pdftotext`, and `pdfinfo`; degrade gracefully with a clear status message if missing.)*

---

## 3. Repository & Module Layout

```text
copinote/
├── Cargo.toml
├── Cargo.lock                 # Recommended: un-ignore in .gitignore for binary crate
├── .gitignore                 # Add .copinote/ (or .copinote/**/.cache/)
├── plan.md                    # Source spec (do NOT modify)
├── implementation.md          # This document
├── src/
│   ├── main.rs                # CLI bootstrap, terminal setup/restore, event loop
│   ├── app.rs                 # App state, Mode enum, action dispatch, focus management
│   ├── config.rs              # Storage root discovery (repo-root/.copinote/ for tests/dev)
│   ├── editor.rs              # ProjectEditor, DomEditor, ChapterEditor, PdfAnnotateState
│   ├── error.rs               # Error types (AppError, StorageError, PdfError)
│   ├── picker.rs              # FilePicker trait & SystemFilePicker (kdialog/zenity/dolphin/xdg-open)
│   ├── domain/
│   │   ├── mod.rs
│   │   ├── project.rs         # Project model & validation
│   │   ├── dom.rs             # DOM model, chapter ordering, slugification
│   │   ├── chapter.rs         # Chapter markdown structure & copinote://ul/<id> links
│   │   └── annotation.rs      # Underline, Rect (normalized), AnnotationsFile schema
│   ├── storage/
│   │   ├── mod.rs
│   │   ├── fs.rs              # Atomic write (temp + rename), slug/path helpers
│   │   └── repo.rs            # CRUD over .copinote/ (projects, doms, chapters, annotations)
│   ├── pdf/
│   │   ├── mod.rs             # PdfBackend trait, PdfInfo, PageBBoxes, WordBox, LineBox
│   │   ├── poppler.rs         # pdftoppm, pdftotext -bbox-layout, pdfinfo implementation
│   │   ├── cache.rs           # .cache/ PNG & bbox cache management
│   │   └── overlay.rs         # Composite normalized underline rects onto RGBA page image
│   ├── command/
│   │   ├── mod.rs             # Command parser & dispatcher
│   │   └── handlers.rs        # /project, /open, /del, /edit, /q, /help
│   └── ui/
│       ├── mod.rs             # Root layout composition
│       ├── browser.rs         # Left-top: Project/DOM/Chapter tree + custom relative line numbers
│       ├── preview.rs         # Left-bottom: Live preview (selected DOM/chapter/underline excerpt)
│       ├── pdf_view.rs        # Right panel: rendered PDF images, scrolling, underline cursor
│       ├── editor.rs          # Right panel: universal /edit views (Project/DOM forms, Chapter Vim buffer)
│       ├── command_bar.rs     # Bottom input box (Command mode + status/count/dirty indicator)
│       └── confirm.rs         # Delete/unsaved-changes confirmation popup
└── tests/
    ├── storage_tests.rs       # CRUD & atomic persistence in repo-root/.copinote/ (or temp fixture)
    ├── navigation_tests.rs    # j/k, <number>j/k, relative line number formatting & alignment
    ├── command_tests.rs       # /project, /open, /del, /edit parsing & error paths
    ├── annotation_tests.rs    # Normalized coord math, multi-line rects, link extraction/lookup
    ├── pdf_poppler_tests.rs   # BBox XML parser unit tests + Poppler smoke test (ignored if no fixture)
    └── ui_tests.rs            # Ratatui TestBackend snapshots for layout, gutter, and modes
```

---

## 4. Storage Layout & Schemas

### 4.1 Directory Structure (`repo-root/.copinote/`)

```text
.copinote/
└── projects/
    └── <project-slug>/
        ├── project.toml
        └── doms/
            └── <dom-slug>/
                ├── dom.toml            # title, source pdf path, chapter order
                ├── document.pdf        # managed read-only copy of source PDF
                ├── annotations.json    # underline & geometry sidecar (source of truth)
                ├── chapters/
                │   ├── 01-intro.md     # sections, subsections, paragraphs
                │   └── 02-methods.md
                └── .cache/             # regeneratable page PNGs & parsed bbox JSON
```

### 4.2 `project.toml`

```toml
version = 1
id = "prj_01j8k..."
name = "Distributed Systems"
slug = "distributed-systems"
description = "Reading notes and paper annotations"
created_at = "2026-12-20T09:00:00Z"
updated_at = "2026-12-20T09:00:00Z"
```

### 4.3 `dom.toml`

```toml
version = 1
id = "dom_01j8k..."
title = "Raft Paper"
slug = "raft-paper"
pdf_file = "document.pdf"
source_path = "/path/to/original/raft.pdf"
pdf_sha256 = "e3b0c442..."
page_count = 18
chapters = [
  "chapters/01-intro.md",
  "chapters/02-consensus.md"
]
created_at = "2026-12-20T09:00:00Z"
updated_at = "2026-12-20T09:00:00Z"
```

### 4.4 `annotations.json`

```json
{
  "version": 1,
  "pdf_sha256": "e3b0c442...",
  "underlines": [
    {
      "id": "ul_01j8k...",
      "page": 3,
      "rects": [
        { "x0": 0.12, "y0": 0.34, "x1": 0.88, "y1": 0.36 },
        { "x0": 0.12, "y0": 0.37, "x1": 0.45, "y1": 0.39 }
      ],
      "quote": "Exact extracted text span for preview and resilience",
      "color": "yellow",
      "chapter": "chapters/02-consensus.md",
      "created_at": "2026-12-20T09:00:00Z"
    }
  ]
}
```

### 4.5 Chapter Markdown (`chapters/*.md`)

Clear separation across sections (`#`), subsections (`##` / `###`), and paragraphs, with clean standard Markdown links back to `annotations.json`:

```markdown
# Chapter 2: Consensus

## 2.1 Leader Election

Paragraph summarizing the election timeout and voting rules.

> "Exact extracted text span for preview and resilience"
> — [p.3](copinote://ul/ul_01j8k...)
```

### 4.6 Normalized Coordinate System

- `pdftotext -bbox-layout` emits coordinates in PDF points (`xMin`, `yMin`, `xMax`, `yMax`) relative to page `(width, height)` with top-left origin.
- Normalize every box into `[0.0, 1.0]`:
  - `x0 = clamp(xMin / page_width, 0.0, 1.0)`
  - `y0 = clamp(yMin / page_height, 0.0, 1.0)`
  - `x1 = clamp(xMax / page_width, 0.0, 1.0)`
  - `y1 = clamp(yMax / page_height, 0.0, 1.0)`
- Multi-line selections store one `Rect` per line segment so underlines hug each line cleanly.
- At render time, scale each `Rect` by the cached image dimensions `(img_w, img_h)` so underlines survive DPI changes and terminal resizes with zero drift.

### 4.7 Write Safety & Edge Cases

- **Atomic writes**: serialize to a sibling temp file and rename onto target (`project.toml`, `dom.toml`, `annotations.json`, `chapters/*.md`).
- **Orphaned links**: `/del` on an underline checks if any chapter `.md` references its `id` and warns before deletion (optionally stripping the link).
- **PDF changed externally**: compare stored `pdf_sha256` on open; warn if mismatched.
- **Scanned / image-only PDFs**: no text bboxes returned; page rendering and scrolling continue to work while text-snapped underlining shows a clear notice.

---

## 5. PDF Rendering & Underline Pipeline

```mermaid
flowchart LR
    A["document.pdf"] --> B["pdfinfo (page count)"]
    A --> C["pdftoppm -png -r DPI"]
    A --> D["pdftotext -bbox-layout"]
    C --> E[".cache/page-N-DPI.png"]
    D --> F[".cache/bboxes.json"]
    E --> G["image RGBA buffer"]
    F --> H["Word/Line Selection Cursor"]
    I["annotations.json"] --> J["Filter by page == N"]
    J --> K["overlay.rs (draw 2-3px line along y1)"]
    G --> K
    K --> L["ratatui-image widget (right panel)"]
```

- **Trait contract (`src/pdf/mod.rs`)**:
  - `page_count(pdf_path) -> Result<usize>`
  - `render_page(pdf_path, page, dpi, out_png) -> Result<PathBuf>`
  - `extract_bboxes(pdf_path) -> Result<Vec<PageBBoxes>>`
- **Caching**: render requested page plus prefetch `page - 1` / `page + 1` in the background (or lazily in Phase 1, then background thread in Phase 4).
- **Underline overlay**: draw a 2–3 px anti-aliased or solid horizontal line at `y = round(rect.y1 * img_h)` across `x = round(rect.x0 * img_w) .. round(rect.x1 * img_w)` in the underline color. Active/selected underline renders slightly thicker or highlighted.

---

## 6. UI/UX Layout & Vim Interaction Model

### 6.1 Screen Layout

```text
+----------------------------------+------------------------------------------+
| Left Panel (split vertically)    | Right Panel (mode-dependent)             |
|                                  |                                          |
| [Browser: Projects & DOMs]       | /open  -> Rendered PDF (read-only)       |
| 1   ▸ Distributed Systems        |           scrolling + underline view     |
| 1     ▸ Raft Paper               |                                          |
|2        ▸ document.pdf           | /edit  -> Context-sensitive editor:      |
|   1       chapters/01-intro.md   |           - Project: metadata form       |
|   2       chapters/02-cons...    |           - DOM: metadata & chapter list |
| -------------------------------- |           - Chapter: Vim markdown editor |
| [Live Preview]                   |           - PDF: underline/annotate mode |
| Excerpt / chapter outline /      |                                          |
| linked underline preview         |                                          |
+----------------------------------+------------------------------------------+
| [NORMAL | 12 | *]  /<command input box when in Command mode>                |
+-----------------------------------------------------------------------------+
```

### 6.2 Relative Line Number Gutter Spec (Browser & Editor)

Per `plan.md`:
- Every non-current row shows its relative distance `|row - cursor|` right-aligned in the standard line-number column (e.g., columns `2..=4`).
- The **current row** displays its **absolute 1-based line number**, **highlighted** (accent color / bold), and **left-indented** (starting at column `0` instead of the other rows' column).

Example with cursor on absolute line `3`:

```text
  2  ▸ Project A
  1    ▸ DOM Alpha
3        document.pdf       <- highlighted, left-aligned at column 0
  1      01-intro.md
  2      02-methods.md
```

- Width calculation: reserve `max(4, abs_digits + 2)` columns so left-indent shift is always clearly visible without clipping content.

### 6.3 Modes & Keybindings

| Mode | Key | Action |
|---|---|---|
| **Normal** | `j` / `k` | Move cursor down / up (1 line) or scroll PDF |
| **Normal** | `<number>j` / `<number>k` | Count-prefixed movement (pending count shown in status bar) |
| **Normal** | `gg` / `G` | Jump to top / bottom |
| **Normal** | `Enter` / `l` / `h` | Expand/collapse tree node or follow `copinote://ul/<id>` link |
| **Normal** | `Tab` | Cycle focus (Browser → Preview → Right Panel) |
| **Normal** | `PgDn` / `PgUp` / `Ctrl-d` / `Ctrl-u` | Page/half-page scroll in PDF view |
| **Normal** | `/` | Enter **Command mode** (focus bottom input box) |
| **Normal** | `Esc` | Clear pending count buffer |
| **Command** | `Enter` | Parse and execute `/<command>` |
| **Command** | `Esc` | Cancel and return to Normal mode |
| **Command** | `Up` / `Down` | Command history |
| **Edit (Chapter)** | `i` / `a` / `o` | Enter Insert mode inside right-panel markdown buffer |
| **Edit (Chapter)** | `Esc` | Return to Edit Normal mode |
| **Edit (Chapter)** | `Ctrl-s` or `/w` | Save chapter `.md` atomically |
| **Edit (PDF Annotate)** | `j` / `k` / `h` / `l` | Move span cursor across extracted lines/words |
| **Edit (PDF Annotate)** | `v` | Toggle visual selection anchor for multi-word/multi-line span |
| **Edit (PDF Annotate)** | `u` | Create/toggle underline for current word or visual selection |
| **Edit (PDF Annotate)** | `c` | Append blockquote + `copinote://ul/<id>` link into active chapter `.md` |

---

## 7. Command Specification (`/<command>`)

| Command | Arguments | Behavior |
|---|---|---|
| `/project <name>` | Required project name | Creates `project.toml` and `doms/` dir under `.copinote/projects/<slug>/`; selects new project |
| `/pdf [start-dir]` | Optional starting directory | Opens external system file explorer/picker (`kdialog` → `zenity` → `dolphin`/`xdg-open` fallback) to pick a `.pdf` file and import/open it as a DOM |
| `/open <pdf-path>` | Path to `.pdf` file | If matching DOM exists (by `pdf_sha256` or slug), opens it; otherwise creates a new DOM under the active project, copies PDF as read-only `document.pdf`, initializes `dom.toml`, `annotations.json`, and `chapters/`. Opens 2-panel read-only split view |
| `/open` | *(none)* | If a PDF/DOM is selected in browser, opens it in the right panel |
| `/edit` | *(none)* | Universal right-panel edit for currently selected entity: **Project** (metadata form), **DOM** (metadata & chapters form), **Chapter** (inline Vim markdown editor), **PDF** (underline/annotate mode) |
| `/chapter <title>` | Chapter title *(helper)* | Creates next numbered `chapters/NN-<slug>.md` in selected DOM and updates `dom.toml` |
| `/del` | *(none)* | Universal delete for currently selected entity (Project, DOM, Chapter, or Underline) with confirmation popup and cascade/reference warning |
| `/w` | *(none)* | Save current right-panel edit buffer/form |
| `/q` | *(none)* | Quit (prompts if unsaved changes exist) |
| `/help` | *(none)* | Toggle keybinding & command help overlay |

---

## 8. Test Plan

1. **Storage & CRUD (`tests/storage_tests.rs`)**
   - Bootstrap `repo-root/.copinote/` (and isolated temp dirs for parallel safety).
   - Create, read, update, and delete Projects, DOMs, Chapters, and Annotations.
   - Verify atomic write behavior and valid `TOML`/`JSON` round-trips.
   - Verify `/del` cascade rules and orphaned underline reference detection.
2. **Vim Navigation & Relative Line Numbers (`tests/navigation_tests.rs`)**
   - `j`/`k`, `<number>j`/`k`, clamping at bounds, `gg`/`G`, pending count clearing on `Esc`.
   - Gutter formatting test: current line shows left-indented absolute line number; surrounding lines show right-aligned relative distances.
3. **Command Parser & Handlers (`tests/command_tests.rs`)**
   - Valid and invalid syntax for `/project`, `/open`, `/edit`, `/del`, `/chapter`, `/w`, `/q`, `/help`.
   - Universal `/edit` dispatch selects the right editor mode for each entity type.
4. **Annotations & Chapter Linking (`tests/annotation_tests.rs`)**
   - Coordinate normalization `[0.0, 1.0]` and inverse scaling across multiple DPIs/resizes.
   - Multi-line selection splits into per-line `rects`.
   - Inserting and parsing `[p.<n>](copinote://ul/<id>)` links in chapter Markdown.
5. **PDF Backend & Overlay (`tests/pdf_poppler_tests.rs`)**
   - Unit tests parsing fixture `pdftotext -bbox-layout` XML (including empty/scanned page case).
   - Overlay pixel verification: confirming underline pixels are drawn at the expected scaled coordinates.
   - Integration smoke test invoking real `pdfinfo`/`pdftoppm`/`pdftotext` on a small generated test PDF.
6. **TUI Snapshot / Render Tests (`tests/ui_tests.rs`)**
   - Ratatui `TestBackend` tests verifying 2-panel split layout, bottom Command mode bar, confirmation modal, and highlighted left-indented current line number styling.

---

## 9. Phased Implementation Roadmap & Status

1. **Phase 1 — Foundation & Storage** *(completed — 6/6 tests passing)*
   - Initialized Cargo binary+library crate, updated `.gitignore` (added `.copinote/`, tracked `Cargo.lock`), created domain models, atomic FS helpers, `.copinote/` repo CRUD, and `tests/storage_tests.rs`.
2. **Phase 2 — Core TUI Shell, Vim Motion & Commands** *(completed — 15/15 tests passing)*
   - Built Ratatui + Crossterm event loop, 2-panel split layout, browser tree with custom left-indented highlighted current line numbers (`format_gutter_cell`), bottom `/` Command mode input bar, `/project`, `/chapter`, `/del`, `/q`, `/help`, plus `tests/navigation_tests.rs`, `tests/command_tests.rs`, and `tests/ui_tests.rs`.
3. **Phase 3 — PDF Viewing (`/open`)** *(completed — 19/19 tests passing)*
   - Implemented `PdfBackend` trait + Poppler CLI backend (`pdfinfo`, `pdftoppm`, `pdftotext -bbox-layout`), `.cache/` PNG & bbox caching, `overlay.rs` underline compositing, SHA-256 DOM reuse on `/open`, `ratatui-image` rendering, and page scrolling + `tests/pdf_poppler_tests.rs`.
4. **Phase 4 — Universal `/edit` & Sidecar Underlining** *(completed — 23/23 tests passing)*
   - Upgraded Command mode bottom input component with filtered suggestions popup and `Tab` autocomplete (ready to match `copitask` styling once provided).
   - Added `src/editor.rs` and `src/ui/editor.rs`: Project metadata form, DOM metadata & chapter reorder manager (`J`/`K`), inline Vim-style Chapter Markdown editor (reusing `format_gutter_cell`, `Ctrl-s`/`/w` save, dirty indicator `*`, live preview sync), and PDF annotate/underline mode (`h`/`j`/`k`/`l` span cursor, `v` visual range, `u` underline persisted to `annotations.json`, `c` cite to chapter, `/del` underline with chapter-link warning & stripping).
   - Added two-way `copinote://ul/<id>` jump via `Enter` in the chapter editor back to the PDF page with active underline highlighting.
   - Added `tests/annotation_tests.rs` and expanded `tests/command_tests.rs`.
5. **Phase 5 — External `/pdf` Picker, Polish & Resilience** *(completed — 26/26 tests passing)*
   - Added `src/picker.rs` (`FilePicker` trait + `SystemFilePicker`: `kdialog` → `zenity` → detached `dolphin`/`xdg-open` fallback) and wired `/pdf [start-dir]` into commands, welcome panel, and `/help`.
   - Added background prefetching for adjacent PDF pages (`current_page - 1` / `current_page + 1`).
   - Added dirty-state confirmation modal (`Mode::ConfirmQuit`: `s` save & quit, `y` discard & quit, `n`/`Esc` cancel) on `/q`.
   - Added startup Poppler tool diagnostic check surfacing missing tools in the status bar.
   - Added mock `FilePicker`, dirty-quit, command-suggestion popup, and chapter-editor gutter tests.

---

## 10. Minor Repo Hygiene Notes

- Add `.copinote/` (or `.copinote/**/.cache/`) to `.gitignore` so test data and cached page PNGs don't pollute `git status`.
- Consider removing `Cargo.lock` from `.gitignore` since `copinote` is a binary crate.

## UI/UX Alignment with `copitask`

Aligned `copinote`'s Ratatui UI/UX with `../copitask` while preserving `copinote`'s `Project -> DOM -> PDF / Chapter` domain and existing commands.

### Changes Made

1. **Layout & Collapsible Right Panel (`src/ui/mod.rs`, `src/ui/right_panel.rs`, `src/app.rs`)**
   - Switched root layout to 3 vertical regions: `Min(0)` workspace, `Length(1)` status bar, and persistent `Length(3)` bordered `Command` box.
   - Replaced `RightPanelView::Welcome` with `RightPanelView::Hidden` so the left column fills 100% width by default and opens in a `40% / 60%` horizontal split on `/open` or `/edit`.
   - `Tab` skips the hidden right panel (`Browser -> Preview -> Browser`); `Esc` closes a clean open right panel back to `Hidden` (dirty editors warn and return focus to `Browser` instead of discarding edits).

2. **Status Bar, Persistent Command Box & Inline Delete (`src/ui/command_bar.rs`, `src/ui/confirm.rs`, `src/command/mod.rs`, `src/app.rs`)**
   - Added `render_status_bar` with per-mode colored solid badges (`NORMAL`, `COMMAND`, `FUZZY`, `DELETE`, `CONFIRM`, `HELP`, `VIM NORMAL`, `VIM INSERT`, `ANNOTATE`, `PREVIEW`, `PANEL`), entity breadcrumb (`target_breadcrumb()`), dirty/pending indicators, and status/error messages or contextual key hints.
   - Added persistent 3-line bordered `Command` input box with inline dimmed ghost-text autocomplete suffix, `Left`/`Right`/`Home`/`End`/`Delete` cursor editing (`command_cursor`), longest-match-first `suggest_commands`, `autocomplete_candidate`, and `Enter`-to-complete-or-run.
   - Highlighted top match in the `Commands` popup with `> ` and `DarkGray` background.
   - Moved `ConfirmDelete` inline into the bottom Command box with a red border (`Confirm Delete`), removing the centered delete modal while keeping `ConfirmQuit` and `Help` popups.

3. **Browser Tree Visuals & Separate Gutter (`src/ui/browser.rs`)**
   - Split the Browser inner area into a separate relative-line-number gutter `List` and tree `List` so the selected row's `DarkGray` highlight starts after the line-number column.
   - Highlighted active border in `Cyan` with `" Browser (Normal) "` title.
   - Replaced `▾`/`▸` fold glyphs with Nerd Font icons (`\u{f115}`/`\u{f07b}`/`\u{f114}` projects, `\u{f02d}` DOMs, `\u{f1c1}` PDFs, `\u{f15c}` chapters).

4. **`ff` Fuzzy Search (`src/app.rs`, `src/ui/command_bar.rs`, `src/ui/mod.rs`)**
   - Added `Mode::FuzzySearch`, `pending_f`, `fuzzy_input`, `fuzzy_cursor`, `fuzzy_selected`, `fuzzy_matches()` (subsequence ranking across all projects, DOMs, PDFs, and chapters including collapsed nodes), and `dim_background`.
   - Results popup (`Results (i/total)`) stays hidden while input is empty, anchors directly above the Command box once typing, cycles with `Tab`/`Shift+Tab`/`Up`/`Down`, and jumps on `Enter` while auto-expanding parent Project/DOM nodes.

5. **Right Panel Badges, Styled Preview & Terminal Cursor Shapes (`src/ui/editor.rs`, `src/ui/pdf_view.rs`, `src/ui/preview.rs`, `src/main.rs`)**
   - Switched right-panel borders to `Magenta` when actively editing or annotating, `Cyan` when focused read-only, and `DarkGray` when unfocused.
   - Unified panel titles to `<Entity>[*] [<BADGE>]` (`[READ-ONLY]`, `[ANNOTATE]`, `[EDIT]`, `[VIM NORMAL]`, `[VIM INSERT]`).
   - Added styled Markdown rendering in `Live Preview` (`#`/`##`/`###` headings, `• ` bullets, `` `code` ``, `**bold**`).
   - Added `crossterm::cursor::SetCursorStyle` switching in `src/main.rs` (`SteadyBar` in Command/Fuzzy/Insert/form inputs, `SteadyBlock` in Chapter Vim Normal, `DefaultUserShape` elsewhere and restored on exit/panic).

### Tests & Verification

- Updated `tests/navigation_tests.rs` to cover `Tab` skipping hidden right panel, cycling once open, and `Esc` closing a clean panel.
- Updated `tests/ui_tests.rs` to cover full-width hidden layout, separate gutter highlight, Nerd Font icons, command ghost-text/longest-match autocomplete, inline `ConfirmDelete`, `ff` fuzzy search jump/auto-expand, `[VIM NORMAL]` badge, and styled Markdown preview.
- Verified with `cargo test`: **28 passed, 0 failed, 0 warnings** (`annotation_tests`: 3, `command_tests`: 6, `navigation_tests`: 4, `pdf_poppler_tests`: 4, `storage_tests`: 6, `ui_tests`: 5).

### Live Preview Initially Hidden

- Added `App::show_preview: bool` (defaults to `false`) in `src/app.rs` so `Browser` fills 100% of the workspace height (and width while the right panel is hidden).
- Automatically enables `show_preview = true` on `/open` (both `open_dom_pdf` and opening PDF via `edit_selected_entity`) and when pressing `l`/`Enter` on a chapter.
- `Esc` resets `show_preview = false` when closing a clean right panel (or hiding standalone preview); `Tab` cycling skips hidden `Preview` and hidden `RightPanel`.
- Updated `src/ui/mod.rs` to split `left_area` `55% / 45%` only when `app.show_preview` is `true`, and otherwise render `Browser` across the full `left_area`.
- Updated `tests/ui_tests.rs` and `tests/navigation_tests.rs` and verified with `cargo test` (**28 passed, 0 failed, 0 warnings**).

### Editable White `/` in Command Mode

- Initialized `command_input = "/"` and `command_cursor = 1` at all 4 entry points into `Mode::Command` in `src/app.rs` (Normal mode, Project editor, DOM editor, Chapter editor).
- Updated `Tab` and `Enter` autocomplete in `src/app.rs` to preserve the leading `/`.
- Updated `autocomplete_candidate` in `src/command/mod.rs` to require a leading `/`.

### PDF Full-Screen Mode Removed

- Removed `App::pdf_fullscreen`, `toggle_pdf_fullscreen()`, the `z` keybinding, and fullscreen branches from `src/app.rs` (`Tab` / `Esc` / `force_close_right_panel`) and `src/ui/mod.rs`.
- Removed `z:full` / `Fullscreen` references from `src/ui/pdf_view.rs`, `src/ui/confirm.rs`, and `tests/pdf_poppler_tests.rs`.
- PDF viewer now always renders in the standard split view layout.

### `/refresh` Subtypes & Chapter Editor `w`/`b` Motions

- Extended `src/pdf/annotations.rs` (using existing `lopdf`) to also extract `/StrikeOut`, `/Text`, and `/FreeText` annotations (skipping note annotations without `/Contents`) alongside `/Underline`, `/Highlight`, `/Squiggly`, and heuristic horizontal `/Line` / `/Ink`.
- Added Vim word-forward (`w`) and word-backward (`b`) motions with `<number>w`/`<number>b` count support and cross-line wrapping to `ChapterEditor` in `src/editor.rs` (`move_word_forward` / `move_word_backward`).
- Wired `w`/`b` inside `handle_right_editor_key` for `RightEditor::Chapter` (Normal and Visual modes) in `src/app.rs` — leaving Browser and Read-only PDF untouched (existing PDF annotate `w`/`b` preserved).
- Updated help text in `src/ui/confirm.rs` and added tests in `tests/annotation_tests.rs` and `tests/pdf_poppler_tests.rs`.
- Updated `resolve_refresh_target()` in `src/app.rs` to also resolve focused `RightEditor::Chapter` and `RightEditor::Dom` editors, and extracted `ensure_dom_chapters()` so `/refresh` creates missing chapter `.md` files on updated/empty-chapter DOMs without double-scanning annotations (preserving `outline.json`).
- Removed the `[CUR]` / `[VIS]` annotate footer line in `src/ui/pdf_view.rs` for a minimal PDF annotate UI (errors still render if present), and added `w/b` to the Chapter editor footer hint in `src/ui/editor.rs`.

### Nested `note` Entities, `c<n>.<slug>.md` Chapters & Staged PDF `:w`

- Added `src/domain/note.rs` and recursive `notes/` CRUD in `src/storage/repo.rs` (`projects/<slug>/notes/<note>.md` with child folder `notes/<note>/<child>.md` and cascading `/del`).
- Wired `/note <title>` (effective on selected `Project` or `Note`), `EntityRef::Note` in the Browser tree (`src/ui/browser.rs`, `src/app.rs`), fuzzy search jump, and `RightEditor::Note(ChapterEditor)` in `src/editor.rs` / `src/ui/editor.rs`.
- Switched chapter-note filenames to `chapters/c<number>.<lowercase-dashed-name>.md` (`src/domain/chapter.rs`) with automatic migration of legacy `NN-<slug>.md` files and `annotations.json` chapter back-references inside `load_dom` / `list_doms` (`src/storage/repo.rs`).
- Narrowed `/edit` to `note` (standalone/nested & chapter) and `pdf` (rejecting `Project` / `DOM`).
- Kept `:` as direct ex-command trigger (`:w`, `:q`, `:q!`, `:wq`) while `/` stays the CRUD Command mode trigger.
- Staged PDF underlines in memory (`PdfViewerState.pending_annotations` + `dirty`) showing `*` in the PDF viewer title until `:w` commits `annotations.json` and links owning chapter notes (`:q` warns while dirty; `:q!` discards).

### Plain `<slug>.md` Chapters, Read-Only PDF Movement Restriction & `NORMAL` Badge

- Dropped the `c<n>.` prefix from chapter-note filenames (`src/domain/chapter.rs`, `src/storage/repo.rs`) so chapters are stored as `chapters/<lowercase-dashed-name>.md` (with `-2`, `-3` collision deduplication).
- Extended `migrate_legacy_chapters()` to automatically rename both `c<n>.<slug>.md` and `<nn>-<slug>.md` files to `<slug>.md` and update `dom.toml` + `annotations.json` references.
- Restricted Normal-mode movement in read-only PDF view (`src/app.rs`) to `j`/`k` (with counts) and `Up`/`Down`, disabling `PgDn`/`PgUp`, `[`/`]`, `Ctrl-d`/`Ctrl-u`, `gg`/`G`, `h`/`Left`, `l`/`Right`, and `Enter`.
- Updated `src/ui/command_bar.rs` to show `NORMAL` instead of `PANEL` when focused on the read-only PDF viewer and to never render green `StatusLevel::Info` status messages globally (red errors stay visible; subtle dark-gray key hints show otherwise).
- Removed the `"Proto: ..."` footer line from normal image mode in `src/ui/pdf_view.rs`.
- Cleared the green `"Opened ..."` status message in `open_dom_pdf()` and `open_chapter_in_pdf()` (`src/app.rs`) while keeping SHA-256 mismatch errors and the missing-page-metadata fallback notice.

### Phase A: Left-Panel `Live Note` & PDF `Insert` Mode

- Added `Focus::LiveNote` and `App::live_note: Option<ChapterEditor>` (`src/app.rs`), auto-loaded with the selected chapter/standalone note (or open PDF's first chapter) whenever a PDF is open.
- Split the left column vertically (`Browser` 45% top / `Live Note` 55% bottom) in `src/ui/mod.rs` using `editor::render_chapter_editor`, with full Normal/Insert/Visual, `w`/`b`, relative line numbers, and `:w` saving (and auto-reloading when clean after committing PDF annotations).
- Wired **`i`** in read-only PDF Normal mode to enter PDF underline **`INSERT`** mode (`Esc` returns to read-only `NORMAL`), keeping `/edit` as an alias. Updated badges in `src/ui/command_bar.rs` and `src/ui/pdf_view.rs`, and cursor shape handling in `src/main.rs`.
- Added `open_pdf_shows_live_note_with_normal_insert_and_i_enters_pdf_insert_mode` in `tests/annotation_tests.rs`.
- Phase B (Google Drive sign-in/sync) remains pending credentials & sync model confirmation.

### Phase B: Google Drive Sign-In & Implicit Auto-Sync

- Added `ureq` (`2.12`, JSON + rustls) and `base64` (`0.21`) in `Cargo.toml`.
- Added `src/remote/`:
  - `mod.rs`: `RemoteStorage` trait, `RemoteFileMeta`, `SyncStatus`, and `should_sync_rel_path` (syncs `projects/`, skips `.cache/`).
  - `oauth.rs`: OAuth 2.0 Authorization Code + PKCE (`S256`) loopback sign-in (`xdg-open`), scope `https://www.googleapis.com/auth/drive.file`, credentials from `COPINOTE_GDRIVE_CLIENT_ID`/`COPINOTE_GDRIVE_CLIENT_SECRET` or `$XDG_HOME/copinote/config.toml`, automatic refresh, and `0600` token persistence (`gdrive_token.json`).
  - `gdrive.rs`: Google Drive REST API v3 client storing files in a visible `copinote/` folder with `appProperties.copinote_path` and `appProperties.copinote_sha256`.
  - `sync.rs`: `reconcile_once` bidirectional reconciliation with `.conflict.md` backups on divergent Markdown edits, plus non-blocking `AutoSyncWorker` that coalesces writes and falls back quietly to local `$XDG_HOME/copinote` when offline/unauthenticated.
- Added CLI subcommands `copinote login`, `copinote logout`, and `copinote sync` in `src/main.rs` and wired implicit `trigger_auto_sync()` hooks on local mutations (`/project`, `/note`, `/chapter`, `/open`, `/refresh`, `/del`, `:w`).
- Added offline tests in `tests/remote_tests.rs` (PKCE, `0600` token file, `.cache/` skip, `.conflict.md` backup, delete propagation, implicit auto-sync, and offline fallback).

### Installed on `PATH`

- Symlinked `/home/cookies/.local/bin/copinote` → `/home/cookies/repos/copinote/target/release/copinote` so rebuilding with `cargo build --release` keeps `copinote` up to date on `PATH`.

### Interactive Google Drive Credential Prompt

- Added `save_credentials()` (atomic write, preserves unrelated `config.toml` keys, `0600` permissions on Unix) and `prompt_credentials_from()` in `src/remote/oauth.rs`.
- When credentials are missing during `copinote login`, prompts for `Client ID` (required) and optional `Client Secret`, saves them under `[gdrive]` in `$XDG_HOME/copinote/config.toml`, and proceeds straight into the browser OAuth PKCE flow.
- Added `prompt_and_save_credentials_preserves_config_and_permissions` in `tests/remote_tests.rs`.

### Remote Storage Indicator

- Added a compact right-aligned remote storage indicator inside `render_status_bar()` (`src/ui/command_bar.rs`) using a horizontal split: `[Local]` (DarkGray when unauthenticated, Red when offline fallback), `[Syncing]` (Yellow), and `[GDrive]` (Cyan).
- Added `renders_remote_sync_indicator_states` in `tests/ui_tests.rs`.

### Google Drive Upload 403 Fix

- Moved `rel_path` out of `appProperties.copinote_path` (which hits Google Drive's 124-byte key+value limit on long chapter paths) into `description: "copinote:<rel_path>"` in `src/remote/gdrive.rs` (keeping `appProperties.copinote_sha256` at 79 bytes and falling back to legacy `appProperties.copinote_path` on reads).
- Cached `rel_path -> remote_id` from `list_files()` to eliminate the redundant per-file lookup GET on upload.
- Added `format_ureq_error()` to surface Google Drive's full HTTP error body and `with_retry()` backoff (up to 3 attempts) for transient `429` / `userRateLimitExceeded` / `rateLimitExceeded` / `5xx` responses.
- Added `gdrive_long_path_description_encoding_and_retry_classification` in `tests/remote_tests.rs`.
- Removed the static yellow `/` prefix in `src/ui/command_bar.rs`, rendering `app.command_input` directly in `Color::White` and positioning the cursor at `app.command_cursor`.
- Updated `tests/command_tests.rs` and `tests/ui_tests.rs` (including assertions for `Color::White` on `/` and deleting `/` with `Backspace`), and verified with `cargo test` (**28 passed, 0 failed, 0 warnings**).

### PDF Rendering Quality & Readability Fix

1. **Higher DPI & explicit anti-aliasing (`src/pdf/cache.rs`, `src/pdf/poppler.rs`)**
   - Raised `DEFAULT_RENDER_DPI` from `150` to `200`.
   - Passed `-aa yes -aaVector yes` explicitly to `pdftoppm`.

2. **High-quality downscaling filter (`src/ui/pdf_view.rs`)**
   - Switched `StatefulImage::default()` from default `FilterType::Nearest` to `Resize::Fit(Some(FilterType::CatmullRom))` to preserve thin glyph strokes.

3. **Fit-Width scrollable viewport & zoom (`src/app.rs`, `src/ui/pdf_view.rs`)**
   - Added `PdfViewMode::{FitWidth, FitPage}` (default `FitWidth`), `crop_fit_width_slice`, cached viewport slicing (`composited_image` + `last_slice_key`), and zoom (`50%..=250%` in `25%` steps).
   - Added PDF reader keys while focused: `j`/`k` scroll within page (stepping to next/prev page at bounds), `[`/`]` and `PgUp`/`PgDn` switch pages directly, `gg`/`G` jump to page top/bottom then first/last page, `w` toggles `Fit-Width`/`Fit-Page`, `+`/`=`/`-` zooms, `t` toggles `Image`/`Text`.
   - Auto-centers active annotation highlight vertically in `Fit-Width` mode, and switches back to `Image` mode when `/edit` starts PDF annotation.

4. **Protocol diagnostics, env override & `B+guard` text fallback (`src/main.rs`, `src/app.rs`, `src/ui/pdf_view.rs`)**
   - Added `COPINOTE_IMAGE_PROTOCOL` (`kitty|sixel|iterm2|halfblocks`) and `COPINOTE_FONT_SIZE` (`WxH`) overrides in `src/main.rs` (helpful for `foot` inside `tmux` where Sixel may fall back to `Halfblocks`).
   - Displayed the active protocol and concise hint in the PDF viewer footer (fitting inside typical 60–64 column right panes).
   - Added `PdfDisplayMode::{Image, Text}` backed by cached `bboxes` (`pdftotext -bbox-layout`), auto-switching to `Text` when `ProtocolType::Halfblocks` is detected **and** page 1 has extractable text (staying on `Image` for scanned/image-only pages).

5. **Tests & Verification**
   - Added `protocol_override_crop_math_and_text_fallback_guard` in `tests/pdf_poppler_tests.rs`.
   - Verified with `cargo test`: **29 passed, 0 failed, 0 warnings**.

### PDF `Fit-Page` Default, RAM-Efficient `Protocol` Cache & Scrolling Performance

1. **Default to `Fit-Page` (`src/app.rs`)**
   - Changed `open_dom_pdf` to initialize `view_mode: PdfViewMode::FitPage` (keeping `w` to toggle `Fit-Width` / `Fit-Page` and `+`/`-` for zoom).
   - Eliminated the redundant double `new_resize_protocol()` + full-page clone on page loads.

2. **RAM-efficient fixed `Protocol` LRU cache (`src/app.rs`, `src/ui/pdf_view.rs`)**
   - Switched from `StatefulProtocol` (`StatefulImage`) to fixed-size `Protocol` (`ratatui_image::Image::new(protocol)`) using `FilterType::CatmullRom`, dropping the decoded ~15.5 MB bitmap immediately after encoding so only compact encoded escape data is retained.
   - Removed the unused `base_image` field and drop `composited_image` in idle `Fit-Page` read-only mode (keeping one decoded image only while actively in `Fit-Width` or `Annotate` mode).
   - Added a bounded LRU cache (`PDF_PROTOCOL_CACHE_CAP = 4`, keyed by `PdfCacheKey { project_slug, dom_slug, page, dpi, area_w, area_h, annotations_rev }`), invalidated cleanly on annotation mutations/underline selection changes.

3. **Single persistent background pre-render & pre-encode worker (`src/app.rs`)**
   - Replaced unbounded `std::thread::spawn` in `prefetch_adjacent_pages()` with `PdfPrefetchWorker` (single worker thread, `mpsc` channels, and `in_flight` deduplication).
   - Pre-renders disk PNGs and pre-encodes `current_page + 1` / `current_page - 1` into `Protocol` off the UI thread with `FilterType::CatmullRom`; `poll_prefetch_results()` drains completed pages into the LRU cache and triggers a redraw if matching the current page.

4. **Zero-copy underline fast path (`src/pdf/overlay.rs`)**
   - Added `apply_underlines_into` (consuming `DynamicImage` without cloning when a page has no underlines) while preserving `apply_underlines` for existing callers/tests.

5. **Event coalescing & dirty-only redraws (`src/main.rs`)**
   - Coalesced all queued `Event::Key` press events (`event::poll(Duration::ZERO)`) before drawing so rapid/held `j`/`k` jumps straight to the target page in one render.
   - Skipped idle redraws when no input, resize, or completed background prefetch occurred.

6. **Tests & Verification**
   - Updated `tests/pdf_poppler_tests.rs` to assert `Fit-Page` default, idle `composited_image.is_none()` after draw, cache retention across page flips, and cache invalidation.
   - Verified with `cargo test`: **29 passed, 0 failed, 0 warnings**.

### Fast Zero-Dep RLE Sixel Encoder, Non-Blocking Latest-Wins Worker & Breadcrumb Cache

1. **Fast zero-dep PDF-tuned RLE Sixel encoder (`src/pdf/sixel.rs`, `src/pdf/mod.rs`)**
   - Replaced `ratatui-image`'s hardcoded `DiffusionMethod::Stucki` + `Quality::HIGH` Sixel encoding with a zero-dependency dither-free RLE Sixel encoder (`FastSixel`, `FastSixelWidget`, `encode_rgb8_fast_sixel`) using a fixed 23-color palette (16-level grayscale ramp + 6 underline colors + cyan annotate highlight tint).
   - Uses `FilterType::CatmullRom` resizing to exact pixel dimensions, RLE-encodes runs (`!<count><ch>`), emits only used palette definitions, and wraps output with `tmux` passthrough when `detect_tmux()` is true.
   - Kept `ratatui-image` `Protocol` for Kitty / iTerm2 / Halfblocks via `RenderedPageImage::{FastSixel, Protocol}`.

2. **Full panel width default (`src/app.rs`)**
   - Changed `open_dom_pdf` back to `PdfViewMode::FitWidth` so pages span the full width of the right panel (with `w` toggling `Fit-Page` and `+`/`-` zooming).

3. **Non-blocking latest-wins background worker (`src/app.rs`, `src/ui/pdf_view.rs`)**
   - Upgraded `PdfPrefetchWorker` with a `Condvar`-backed priority `VecDeque` (`enqueue_priority` pushes to front and bumps `desired_gen`, `enqueue_prefetch` pushes to back) so stale skipped pages are aborted immediately.
   - On `Fit-Page` read-only cache misses, `reload_pdf_page_image()` enqueues non-blockingly and shows `[loading]` in the title instead of freezing the UI thread.

4. **Cached status-bar breadcrumb (`src/app.rs`, `src/ui/command_bar.rs`)**
   - Added `App::cached_breadcrumb`, updated inside `refresh_preview()`, removing repeated per-frame `load_project()` / `load_dom()` TOML reads in `render_status_bar()`.

5. **Tests & Verification**
   - Added `fast_sixel_encoder_uses_rle_and_tmux_passthrough` and updated `protocol_override_crop_math_and_text_fallback_guard` in `tests/pdf_poppler_tests.rs`.
   - Verified with `cargo test`: **30 passed, 0 failed, 0 warnings** (`pdf_poppler_tests` time dropped from 3.79s to 1.65s).
   - Built release binary with `cargo build --release`.

### Sixel Blurriness & `tmux` Pane Clipping Fix

1. **Raw Sixel by default in `tmux` + 6-px band clamping (`src/pdf/sixel.rs`, `src/app.rs`)**
   - Defaulted `should_use_tmux_passthrough()` to `false` so `tmux 3.8` clips raw Sixel strictly inside the pane instead of bypassing bounds via `\x1bPtmux;` passthrough (opt-in via `COPINOTE_TMUX_PASSTHROUGH=1|true|yes|on`).
   - Clamped `max_h` and `target_h` down to multiples of 6 pixels so Sixel bands never overflow the pane's bottom border.
   - Switched Sixel header from `P2=1` to `P2=0` (opaque background) to prevent stale text bleeding through.

2. **Real `foot` cell pixel size via `crossterm::terminal::window_size()` (`src/main.rs`)**
   - When `Picker::from_query_stdio()` fails or falls back to `(8, 16)`, reads kernel `TIOCGWINSZ` dimensions via `crossterm::terminal::window_size()` to compute exact `(width / columns, height / rows)`.
   - Keeps `COPINOTE_FONT_SIZE=WxH` and `COPINOTE_IMAGE_PROTOCOL` as highest-priority overrides.

3. **Text-clarity levels curve (`src/pdf/sixel.rs`)**
   - Added `grayscale_level_for_luma()` (`<= 48 -> 0`, `>= 232 -> 15`, linear stretch in between) so thin anti-aliased strokes remain dark and crisp after `CatmullRom` downscaling.

4. **Fullscreen PDF toggle (`z`) & footer diagnostics (`src/app.rs`, `src/ui/mod.rs`, `src/ui/pdf_view.rs`)**
   - Added `App::pdf_fullscreen` and `toggle_pdf_fullscreen()` bound to `z` in the focused PDF pane (expands PDF across 100% terminal width; resets on `Esc` close).
   - Updated the PDF footer to display active cell pixel size and `tmux` mode (e.g., `Proto: Sixel 10x20 raw | Fit-Width 100% | w:fit z:full +/-:zoom t:text`).

5. **Tests & Verification**
   - Expanded `fast_sixel_encoder_uses_rle_and_tmux_passthrough` and `protocol_override_crop_math_and_text_fallback_guard` in `tests/pdf_poppler_tests.rs`.
   - Verified with `cargo test`: **30 passed, 0 failed, 0 warnings**.
   - Rebuilt release binary with `cargo build --release`.

### Full-Color `icy_sixel` (`DiffusionMethod::None`, `Quality::LOW`) & Mild Sharpen

- Added `icy_sixel = "0.1.3"` directly to `Cargo.toml` (already present in `Cargo.lock`).
- Replaced the 23-color fixed palette encoder in `src/pdf/sixel.rs` with `icy_sixel::sixel_string(..., PixelFormat::RGB888, DiffusionMethod::None, MethodForLargest::Auto, MethodForRep::Auto, Quality::LOW)` so book covers, colored headings, code blocks, links, underlines, and subpixel anti-aliased text fringes render with accurate adaptive 256 colors and no Stucki dithering noise.
- Added a mild `unsharpen(0.6, 8)` pass in `FastSixel::from_image` when downscaling after `FilterType::CatmullRom`.
- Retained 6-px band height clamping, raw Sixel default in `tmux` (`COPINOTE_TMUX_PASSTHROUGH=1` opt-in), `crossterm::terminal::window_size()` cell sizing, and the `z` fullscreen PDF toggle.
- Updated `fast_sixel_encoder_preserves_colors_and_tmux_passthrough` in `tests/pdf_poppler_tests.rs` to assert accurate adaptive navy-blue color preservation, valid framing, `tmux` passthrough wrapping, and 6-px band clamping.
- Verified with `cargo test` (**30 passed, 0 failed, 0 warnings**) and rebuilt release binary with `cargo build --release`.

### Default `COPINOTE_IMAGE_PROTOCOL` to `sixel`

- Updated `src/main.rs` so `picker.set_protocol_type(...)` defaults to `ProtocolType::Sixel` whenever `COPINOTE_IMAGE_PROTOCOL` is unset or invalid (still overridden by `COPINOTE_IMAGE_PROTOCOL=kitty|iterm2|halfblocks|sixel`).
- Verified with `cargo test` (**30 passed, 0 failed, 0 warnings**) and rebuilt release binary (`cargo build --release`).

### Lazy Per-Page `bboxes` Cache (RAM Optimization)

- Added `bboxes_dir`, `page_bboxes_json_path`, and `get_or_extract_page_bboxes` in `src/pdf/cache.rs`:
  - Fast path reads only `.cache/bboxes/page-{page}.json` (~32 KB avg on `Docker Deep Dive`).
  - Migration path splits legacy monolithic `.cache/bboxes.json` once into per-page files and returns only the requested page.
  - Extract path runs `backend.extract_bboxes`, writes per-page files (no new monolithic `bboxes.json`), and returns only the requested page.
  - Preserved `get_or_extract_bboxes` for existing callers/tests.
- Replaced `PdfViewerState::bboxes: Vec<PageBBoxes>` with `current_bboxes: Option<PageBBoxes>` in `src/app.rs` and added `App::ensure_current_page_bboxes()`:
  - In `Sixel`/image mode, `/open` skips `bboxes` completely (`current_bboxes: None`, ~0 MB).
  - Loads lazily on `t` (`Text` view), `/edit` (`Annotate`), or `Halfblocks` fallback check on `/open`.
  - Drops `current_bboxes` immediately on page change (reloaded only when in `Text` or `Annotate` mode), on exiting `Annotate` in `Image` mode, on toggling back to `Image` mode, and on closing the right panel.
- Added `lazy_per_page_bboxes_cache_and_legacy_migration` in `tests/pdf_poppler_tests.rs`.
- Verified with `cargo test` (**31 passed, 0 failed, 0 warnings**) and rebuilt release binary (`cargo build --release`).

## `plan.md` Alignment: `/open`-Only PDF Viewer, Chapter Outline Jump & Vim Visual Mode (`Ctrl+q` Block)

1. **Only `/open` opens the right-panel PDF viewer (`src/app.rs`, `src/command/handlers.rs`)**
   - Split PDF import from viewing: added `App::import_pdf_to_dom()` and changed `/pdf` (`pick_and_open_pdf`) to extract the PDF into a DOM (plus outline chapters) and select it in the Browser **without** opening the right panel.
   - Restricted `/open` (with no arguments) strictly to `EntityRef::Pdf` selected (rejects Project/DOM/Chapter; kept `/open <pdf-path>` for compatibility).
   - Blocked `l`/`Right`/`Enter` on `EntityRef::Pdf` from opening the viewer (shows `"Run /open to view this PDF"`).
   - Updated `/edit` on `EntityRef::Pdf` to require the PDF to already be open via `/open` (Project/DOM/Chapter `/edit` still opens its right-panel editor).

2. **PDF Outline Extraction & `<Enter>` on Chapter → PDF Page (`src/pdf/mod.rs`, `src/pdf/poppler.rs`, `src/domain/chapter.rs`, `src/domain/mod.rs`, `src/storage/repo.rs`, `src/app.rs`)**
   - Added `OutlineEntry` and `PdfBackend::extract_outline()` (implemented via `pdftohtml -xml -i -f 1 -l 1 -stdout` and `parse_pdftohtml_outline_xml` using existing `quick-xml`).
   - Added `Chapter::new_with_outline()` and `Repository::create_chapter_with_outline()`, emitting YAML `page: <N>` frontmatter and `## <Subsection>` headings from child outline entries during `/pdf` import.
   - Added `parse_chapter_frontmatter_page()` and `resolve_chapter_page()` (frontmatter `page:` → first underline link `[p.N](copinote://ul/<id>)` → fallback `1`).
   - Pressing `Enter` on a `Chapter` in the Browser opens its DOM PDF (if not already open), jumps straight to the resolved page, and focuses the PDF viewer; `l`/`Right` still opens/focuses `Live Preview`.

3. **Vim Visual & `Ctrl+q` Visual Block Modes (`src/editor.rs`, `src/app.rs`, `src/main.rs`, `src/ui/*`)**
   - Added `Mode::Visual` (`VIM VISUAL`) and `Mode::VisualBlock` (`VIM V-BLOCK`) with `Color::LightMagenta` badges, `Color::Blue` selection highlights, and `SteadyBlock` cursor shape.
   - **Browser (left panel):** `v` enters Visual row-range select, `Ctrl+q` enters Visual Block select; supports `j`/`k`, `<n>j`/`<n>k`, `gg`/`G`, `o` (swap anchor), `Esc` (cancel), and `d`/`x` (inline `ConfirmDelete` with safe child→parent `DeleteTarget::Batch` deletion).
   - **`ChapterEditor` (right panel):** added `EditorVisualKind::{Char, Block}` (`v` / `Ctrl+q`), `o` anchor swap, `0`/`$` motions, `y` yank, `d`/`x` char-wise and rectangular block deletion, `p`/`P` paste, and `[VIM VISUAL]` / `[VIM V-BLOCK]` titles + `Blue` highlight rendering.
   - **`PdfAnnotate`:** aligned `visual_anchor` active status badge with `VIM VISUAL`.
   - Updated Help overlay in `src/ui/confirm.rs`.

4. **Tests & Verification**
   - Updated `pdf_command_external_picker_outcomes` in `tests/command_tests.rs`.
   - Added `outline_extraction_and_enter_on_chapter_jumps_to_pdf_page` in `tests/pdf_poppler_tests.rs`.
   - Added `browser_visual_and_ctrl_q_block_select_and_delete` and `chapter_editor_visual_and_ctrl_q_block_yank_delete_paste` in `tests/ui_tests.rs`.
   - Fixed Browser `List::highlight_style` to stay `Color::Blue` during Visual selection so the cursor row matches the rest of the selected range.
   - Verified with `cargo test` (**34 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### PDF Viewer: `Fit-Width` Only, `Up`/`Down` Page Movement & `w`/`b` Word Movement

- Removed `PdfViewMode`, `PdfViewerState::view_mode`, `App::toggle_pdf_view_mode()`, and all `Fit-Page` branches in `src/app.rs` and `src/ui/pdf_view.rs` (`Fit-Width` is now the only view mode, with `+`/`-` zoom and `z` fullscreen).
- Removed unused `desired_gen` / `priority_gen` / `enqueue_priority` dead code from `PdfPrefetchWorker` in `src/app.rs`.
- Rebound `Up`/`Down` arrows in the focused PDF viewer to previous/next page (`pdf_goto_page`), while `j`/`k` scroll smoothly within the page.
- Added `App::pdf_move_word_right()` / `pdf_move_word_left()` bound to `w`/`b` strictly inside the focused PDF viewer (both read-only and annotate modes, supporting `<number>w`/`<number>b` and lazy `ensure_current_page_bboxes()`; inactive in Browser and Live Preview).
- Updated PDF footer (`src/ui/pdf_view.rs`) and Help overlay (`src/ui/confirm.rs`).
- Updated `protocol_override_crop_math_and_text_fallback_guard` in `tests/pdf_poppler_tests.rs` to assert `Up`/`Down` page flips, `w`/`b` word movement in the PDF viewer, and `w`/`b` no-op in Browser.
- Verified with `cargo test` (**34 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Removed `w`/`b` in Read-Only PDF Viewer Mode

- Removed `KeyCode::Char('w')` / `KeyCode::Char('b')` handlers from `handle_normal_key()` and removed `pdf_move_word_right()` / `pdf_move_word_left()` in `src/app.rs` so stray `w`/`b` presses in read-only PDF mode are no-ops and do not lazily load `bboxes`.
- Kept `w`/`b` (and `<n>w`/`<n>b`) active inside `handle_pdf_annotate_key()` for PDF annotate mode.
- Updated PDF footer (`src/ui/pdf_view.rs`) and Help overlay (`src/ui/confirm.rs`).
- Updated `protocol_override_crop_math_and_text_fallback_guard` in `tests/pdf_poppler_tests.rs`.
- Verified with `cargo test` (**34 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Ex Commands (`:w`, `:q`, `:q!`, `:wq`) Replacing `/w` and `Ctrl+S`

- Removed `/w` (`Command::Write`, `"w" | "write"` parsing, and `COMMAND_SPECS` entry) in `src/command/mod.rs` and `src/command/handlers.rs`.
- Removed `Ctrl+S` save handler from `handle_normal_key()` in `src/app.rs`.
- Added `handlers::execute_ex()` supporting `:w`, `:q`, `:q!`, and `:wq` (plus `App::force_close_right_panel()`):
  - When an editor is active: `:w` saves, `:q` closes if clean (errors if dirty), `:q!` discards & closes, `:wq` saves & closes.
  - When no editor is active: `:w` reports no active editor, `:q` runs `request_quit()`, `:q!` quits immediately, `:wq` runs `request_quit()`.
- Bound `:` in `Normal` mode and non-insert right-panel editors (`ChapterEditor`, `DomEditor` when not editing title, `ProjectEditor` when field 0 is empty) to open the bottom Command input box initialized to `":"`.
- Suppressed the `/` `Commands` autocomplete popup for `:...` inputs and showed title `" Ex Command (:w, :q, :q!, :wq | Esc: cancel) "` in `src/ui/command_bar.rs`.
- Updated hints across `src/app.rs`, `src/ui/command_bar.rs`, `src/ui/editor.rs`, and `src/ui/confirm.rs`.
- Updated `tests/annotation_tests.rs` and `tests/command_tests.rs` (added `ex_commands_w_q_qbang_and_wq`, verified `/w` is unknown and `Ctrl+S` no longer saves).
- Verified with `cargo test` (**35 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Auto-Parse PDF Outline & Lazy Chapter Markdown Linking

- **Cached outline extraction (`src/pdf/cache.rs`):** Added `outline_json_path`, `load_cached_outline`, and `get_or_extract_outline` storing parsed PDF bookmarks in `.cache/outline.json`.
- **Auto-parse on `/pdf` and `/open` (`src/app.rs`):** Added `ensure_dom_outline_parsed()` and wired both `import_pdf_to_dom()` (`/pdf`, for new and existing DOMs) and `open_dom_pdf()` (`/open`) to extract/cache the outline into `.cache/outline.json` without eagerly writing `.md` files.
- **Virtual outline chapters (`src/app.rs`, `src/ui/browser.rs`):** Added `EntityRef::OutlineChapter { project_slug, dom_slug, title, page, subsections }` rendered with `(ICON_CHAPTER, Color::DarkGray)` for outline entries that do not yet match a file in `dom.chapters` (via `chapter_rel_slug` / `chapter_rel_matches_slug`).
- **Lazy creation & logical linking (`src/app.rs`):** Added `ensure_outline_chapter_materialized()` (creates `chapters/*.md` with `page: <N>` frontmatter and `## <Subsection>` headings, updating `dom.toml` without OS symlinks).
  - Pressing `Enter` on an unannotated `OutlineChapter` creates and links the `.md` file, opens the DOM PDF (if not already open), and jumps straight to its `page` with focus on the PDF viewer.
  - Running `/edit` on an unannotated `OutlineChapter` creates and links the `.md` file and opens it in `ChapterEditor`.
- **Updated navigation/UI helpers (`src/app.rs`):** Handled `EntityRef::OutlineChapter` across `reload_tree`, `fuzzy_matches`, `refresh_preview`, `target_breadcrumb`, `active_project_slug`, `selected_dom_context`, `collapse_current`, `execute_confirmed_delete`, `PendingDelete::from_entity`, `edit_selected_entity`, and `expand_or_open_current`.
- **Tests & Verification:** Fixed missing imports in `tests/pdf_poppler_tests.rs` and ran `cargo test` (**36 passed, 0 failed, 0 warnings**; `auto_parse_outline_on_open_and_lazy_create_on_enter` passing); release build previously passed (`cargo build --release`, 0 warnings).

### Eager Auto-Parse PDF into Structured Chapter Markdown Files

Updated to match the revised `plan.md` spec (replacing lazy virtual outline rows with eager structured chapter generation on `/pdf` and `/open`):

- **PDF page text extraction (`src/pdf/mod.rs`, `src/pdf/poppler.rs`):** Added `PdfBackend::extract_page_texts(&self, pdf_path)` (default `Ok(Vec::new())`) and implemented it in `PopplerBackend` via `pdftotext <pdf> -` split on form-feed (`\x0c`) in `split_pdftotext_pages()`.
- **Recursive structured chapter builder (`src/domain/chapter.rs`, `src/domain/mod.rs`, `src/storage/repo.rs`):**
  - Added `ChapterSection`, `extract_paragraphs()`, `Chapter::new_structured()`, and `Repository::create_structured_chapter()`.
  - Emits YAML `page: <N>` frontmatter, `# <Chapter>`, recursive `## <Section>` / `### <Subsection>` headings (clamped to `######`), and clean extracted paragraphs across each section's page span using a pre-order heading-matching cursor (avoids duplicating or dropping text for same-page siblings).
  - Appends a `## Annotations` section with `copinote://ul/<id>` blockquotes for any existing `annotations.json` underlines inside the chapter's page range.
  - Falls back to a clean structural skeleton when a page range has no extractable text (e.g., scanned PDF).
- **Eager idempotent auto-parse on `/pdf` and `/open` (`src/app.rs`):**
  - Replaced `ensure_dom_outline_parsed()` / `ensure_outline_chapter_materialized()` with `auto_parse_pdf_chapters()`.
  - Reuses `.cache/outline.json`; skips `pdftotext` and file writes entirely when all chapter slugs already exist in `dom.chapters` (never overwrites or duplicates user-edited chapters).
  - When a PDF has no embedded outline bookmarks and no chapters exist yet, creates a single fallback chapter (`01-<dom-title>.md`) covering pages `1..=page_count`.
- **Cleanup (`src/app.rs`, `src/ui/browser.rs`):** Removed virtual `EntityRef::OutlineChapter`, `chapter_rel_matches_slug`, and unused `load_cached_outline` import.
- **Tests & Verification:**
  - Replaced `auto_parse_outline_on_open_and_lazy_create_on_enter` with `auto_parse_chapters_with_sections_subsections_and_paragraphs` in `tests/pdf_poppler_tests.rs` (verifying `split_pdftotext_pages`, recursive `#`/`##`/`###` headings, extracted paragraphs, `## Annotations` linking, idempotency across re-open without overwriting user edits, and no-outline fallback).
  - Updated `tests/annotation_tests.rs` chapter numbering/order expectations (`01-raft.md` / `01-paper.md` auto-created before manual `/chapter` additions).
  - Verified with `cargo test` (**36 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Keep Browser Focus When Pressing `Enter` on a Chapter

- Updated `App::open_chapter_in_pdf()` (`src/app.rs`) to keep `self.focus = Focus::Browser` after opening the PDF and jumping to the chapter's page, and to restore the selected chapter row (`select_chapter`) when `open_dom_pdf()` opens the PDF for the first time.
- Updated `outline_extraction_and_enter_on_chapter_jumps_to_pdf_page` in `tests/pdf_poppler_tests.rs` to assert `Focus::Browser` and preserved chapter selection.
- Verified with `cargo test` (**36 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### `plan.md` Streamlining: XDG Storage, `q` Quit, Remove Live Preview & Hide `DOM` Row

- **XDG storage root (`src/config.rs`, `src/main.rs`):** Added `Config::from_xdg()` and `Config::from_env_values()` resolving `XDG_HOME/copinote` → `XDG_DATA_HOME/copinote` → `$HOME/.local/share/copinote` (fallback to `Config::discover_from(cwd)`). Switched `src/main.rs` to `Config::from_xdg(cwd)` (keeping `Config::for_repo_root` for tests) and deleted the repo-local `.copinote/` directory.
- **Quit with `q` instead of `/q` (`src/command/mod.rs`, `src/command/handlers.rs`, `src/app.rs`, `src/ui/confirm.rs`, `src/ui/command_bar.rs`):** Removed `Command::Quit`, `"q" | "quit"` command parsing, and the `"q"` entry from `COMMAND_SPECS`. Bound Normal-mode `q` in `src/app.rs` to `self.request_quit()` (prompts on dirty editors; `:q`, `:q!`, `:wq` remain active). Updated Help overlay and command hints.
- **Removed `Live Preview` panel (`src/ui/mod.rs`, deleted `src/ui/preview.rs`, `src/ui/command_bar.rs`, `src/app.rs`):** Removed `Focus::Preview`, `App::show_preview`, `preview_scroll`, `preview_text`, and vertical left-panel splitting so the Browser always fills 100% of the left column. `Tab` toggles `Browser ↔ RightPanel` when open and skips when hidden.
- **Hidden intermediate `DOM` row (`src/app.rs`):** Updated `reload_tree()` and `fuzzy_matches()` to display `Project → PDF → Chapters` directly (using `dom.title` as the PDF node label and breadcrumb `Project > <PDF title>`), while keeping existing on-disk `doms/` storage layout compatible and retaining existing auto-parse on `/pdf` and `/open`. Expanding/collapsing chapters now works directly on the PDF node (`l`/`Enter` expand, `h` collapses or jumps back to `Project`, `h` on a chapter jumps back to its parent PDF).
- **Tests & Verification:**
  - Added `resolves_xdg_storage_root_precedence` in `tests/storage_tests.rs`.
  - Updated `tests/command_tests.rs` (`/q` unknown, Normal-mode `q` quits & prompts when dirty), `tests/navigation_tests.rs` (`Project → PDF → Chapter` tree & 2-pane `Tab`), `tests/ui_tests.rs` (removed `Live Preview` assertions/test), and `tests/annotation_tests.rs` (tests `DomEditor` directly).
  - Verified with `cargo test` (**36 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Restrict App Exit Strictly to Normal-Mode `q`

- Removed accidental `KeyCode::Char('q')` quit arms from Browser `handle_visual_key()` and both `ChapterEditor` (Normal and Visual) handlers in `src/app.rs`.
- Removed the `Ctrl+C` immediate quit shortcut in `handle_normal_key()` (`src/app.rs`).
- Updated `:q`, `:q!`, and `:wq` in `src/command/handlers.rs` so they only save/close an active right-panel editor; when no editor is active, they show `"q: exit"` without exiting.
- Kept only `handle_normal_key` → `KeyCode::Char('q')` as the app exit keybinding (still prompting via `ConfirmQuit` on dirty editors).
- Extended `ex_commands_w_q_qbang_and_wq` in `tests/command_tests.rs` to verify `:q`/`:q!`:`:wq` (no active editor), `Ctrl+C`, and Visual-mode `q` do not exit, while Normal-mode `q` does.
- Verified with `cargo test` (**36 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Unwrap `Part` Containers & Filter Front/Back-Matter in Outline Auto-Parse

- **Root cause:** `auto_parse_pdf_chapters()` previously only read top-level (L1) entries from `.cache/outline.json`, turning `Part 1` / `Part 2` wrappers and front-matter (`Table of Contents`, `About this edition`, `About the author`) into chapter files instead of the real nested chapters (`1..16`).
- **Fix (`src/app.rs`):** Added `is_part_container()`, `is_non_chapter_front_or_back_matter()`, and `extract_chapter_entries()` to recursively flatten `Part ...` container entries into their child chapters and skip common front/back-matter headings (falling back to the raw outline if filtering would drop everything).
- **Existing DOM reset:** Cleared the 6 old `.md` files and reset `chapters = []` in `~/.local/share/copinote/projects/sr-quantum/doms/docker-deep-dive-zero-to-docker-in-a-single-book/dom.toml` so the next `/open` regenerates all 19 chapter files (`0: About the book`, `1..16`, `What next`, `Terminology`) with exact PDF page numbers.
- **Tests & Verification:** Added `unwraps_part_containers_and_filters_front_matter` in `tests/pdf_poppler_tests.rs`. Verified with `cargo test` (**37 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### `Enter` Toggle on Project/PDF & Focus-Aware `/edit` PDF Routing

- **`Enter` toggles open/close (`src/app.rs`):** Updated `expand_or_open_current()` so pressing `Enter` toggles `expanded_projects` (for `Project`) and `expanded_doms` (for `Pdf` and `Dom`). `l`/`Right` remains idempotent expand and `h`/`Left` remains collapse/jump-to-parent.
- **Focus-aware & auto-opening `/edit` on PDF (`src/app.rs`):**
  - Extracted `enter_pdf_annotate_mode(project_slug, dom_slug)` in `App`.
  - Updated `edit_selected_entity()` to check `self.focus == Focus::RightPanel && matches!(self.right_panel, RightPanelView::OpenDom { .. })` first so `/edit` while focused on the open PDF viewer always enters PDF annotate mode (even if Browser selection rests on a `Chapter` `.md` row).
  - Updated `/edit` on a closed `EntityRef::Pdf` row to automatically call `open_dom_pdf()` and enter PDF annotate mode in one step instead of refusing until `/open` is run.
  - `/edit` while focused in the Browser on a `Chapter` `.md` row continues to open `RightEditor::Chapter`.
- **Tests & Verification:**
  - Extended `expand_collapse_and_tab_focus_cycling` in `tests/navigation_tests.rs` to assert `Enter` toggles both `Project` and `Pdf` nodes while `l` stays idempotent.
  - Added `edit_on_closed_pdf_or_focused_pdf_viewer_enters_annotate_mode` in `tests/annotation_tests.rs` covering all three `/edit` routing paths.
  - Updated `pdf_command_external_picker_outcomes` in `tests/command_tests.rs` for `/edit` auto-opening a closed PDF.
  - Verified with `cargo test` (**38 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Underline-Only Chapter Markdown & Page-Aware Underline Routing

Updated to match the revised `plan.md` spec (`contain underlined texts only from user`):

- **Underline-only chapter Markdown (`src/domain/chapter.rs`):**
  - `Chapter::new()` now writes only `# <Title>` (removed placeholder `## Section / ### Subsection / Paragraph annotation.`).
  - `Chapter::new_structured()` / `Chapter::new_with_outline()` now write only YAML `page: <N>` frontmatter, `# <Title>`, and existing user-created underline blockquotes (`copinote://ul/<id>`) whose page falls in `section.page..=end_page` (no PDF body text dump, no empty outline subsections, no placeholder text).
  - Removed obsolete heading-matching and page-line slicing helpers (`normalize_heading_match`, `flatten_sections`, `find_heading_line`, `collect_page_lines`).
- **Faster auto-parse (`src/app.rs`):** `auto_parse_pdf_chapters()` no longer invokes `pdftotext` (`extract_page_texts`) during `/pdf` or `/open`.
- **Page-aware underline routing & auto-append (`src/app.rs`):**
  - Added `find_chapter_for_page()` (selects the latest chapter with frontmatter `page <= target_page`, falling back to the first chapter or last if none have frontmatter).
  - Added `append_underline_to_chapter_if_missing()` (idempotent duplicate guard checking `copinote://ul/<id>)`).
  - Updated `underline_selection()` (`u`) to link and immediately append the underline blockquote into its owning chapter `.md`.
  - Updated `cite_active_underline_to_chapter()` (`c`) to use `find_chapter_for_page()` and deduplicate already-cited underlines.
- **Existing DOM reset:** Removed the 19 old chapter `.md` files and reset `chapters = []` in `~/.local/share/copinote/projects/sr-quantum/doms/docker-deep-dive-zero-to-docker-in-a-single-book/dom.toml`.
- **Tests & Verification:**
  - Updated `tests/pdf_poppler_tests.rs` (`outline_extraction_and_enter_on_chapter_jumps_to_pdf_page` and `auto_parse_chapters_with_sections_subsections_and_paragraphs`) to verify underline-only output and absence of PDF body dumps/placeholders.
  - Updated `tests/annotation_tests.rs` (`pdf_annotate_underline_cite_two_way_jump_and_delete_strips_link`) to verify `u` routes & auto-appends to the owning chapter (`01-paper.md`) and `c` does not duplicate links.
  - Verified with `cargo test` (**38 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Detect & Import Embedded PDF `/Underline` and `/Highlight` Annotations (`lopdf`)

- **Root cause:** Poppler CLI (`pdfinfo`, `pdftoppm`, `pdftotext`, `pdftohtml`) does not extract PDF `/Annots` entries, so pre-existing embedded `/Highlight` / `/Underline` annotations inside `document.pdf` were never imported into `annotations.json` or chapter `.md` files.
- **Dependency (`Cargo.toml`):** Added pure-Rust `lopdf v0.48.0`.
- **Extractor (`src/pdf/annotations.rs`, `src/pdf/mod.rs`, `src/pdf/poppler.rs`):**
  - Added `ExtractedPdfAnnotation` and `PdfBackend::extract_annotations()`.
  - Implemented `extract_pdf_annotations()` in `src/pdf/annotations.rs` reading `/Underline` and `/Highlight` entries per page, resolving inherited `/CropBox`/`/MediaBox`, flipping bottom-left `/QuadPoints` (and `/Rect` fallback) to top-left `NormalizedRect`s, mapping `/C` RGB to the nearest Copinote color, and decoding UTF-16BE / UTF-16LE / UTF-8 / PDFDocEncoding `/Contents`.
  - Delegated `PopplerBackend::extract_annotations()` to it.
- **Idempotent import & stale-link repair (`src/app.rs`):**
  - Added `App::import_embedded_pdf_annotations()` (with `normalize_quote`, `rects_nearly_equal`, and `extract_text_for_rects` fallback when `/Contents` is empty).
  - Always runs at the end of `auto_parse_pdf_chapters()` (even when all chapter `.md` files already exist), deduplicating against existing `annotations.json` entries, appending quotes into each owning chapter `.md`, and repairing stale `chapter` fields on existing underlines.
- **Tests & Real-PDF Verification:**
  - Added `embedded_pdf_annotations_coord_math_color_and_idempotent_import` in `tests/pdf_poppler_tests.rs`.
  - Verified on Docker Deep Dive (`~/.local/share/copinote/projects/sr-quantum/doms/docker-deep-dive-zero-to-docker-in-a-single-book/`): imported all **5** embedded yellow `/Highlight` annotations on pages 14–15 into `chapters/02-1-containers-from-30-000-feet.md`, repaired the **2** stale `chapter` fields (`p.13` → `01-0-about-the-book.md`, `p.26` → `04-3-getting-docker.md`), and confirmed re-running imported **0** duplicates (`7` total underlines).
  - Verified with `cargo test` (**39 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Add `/refresh` Command for External PDF Underlines & Highlights

- **Command & dispatch (`src/command/mod.rs`, `src/command/handlers.rs`):** Added `Command::Refresh` (`/refresh`, no args), `COMMAND_SPECS` entry, and dispatch to `App::refresh_active_pdf_annotations()`.
- **Source PDF sync (`src/storage/repo.rs`):** Added `Repository::sync_dom_pdf_from_source()` comparing `dom.source_path`'s SHA-256 against `dom.pdf_sha256`; when changed externally, atomically replaces the managed read-only `document.pdf` and updates `pdf_sha256` in both `dom.toml` and `annotations.json`. Degrades gracefully if `source_path` is missing.
- **Selective cache clear (`src/pdf/cache.rs`):** Added `clear_rendered_page_pngs()` removing only `.cache/page-*.png` files while preserving `.cache/outline.json` and `.cache/bboxes/`.
- **Refresh flow (`src/app.rs`):** Added `resolve_refresh_target()` and `refresh_active_pdf_annotations()`:
  - Syncs `source_path` → `document.pdf` if changed, clears stale rendered PNGs and viewer caches.
  - Re-runs idempotent `import_embedded_pdf_annotations()` (additive, never deletes existing Copinote underlines/notes).
  - Reloads the open PDF viewer image/protocol if affected, and reloads any clean (`!dirty`) open `ChapterEditor` buffer for that DOM (leaving dirty buffers intact with a status note).
- **UI hints (`src/ui/confirm.rs`, `src/ui/command_bar.rs`):** Added `/refresh` to the Help overlay and status bar hint.
- **Tests & Verification:**
  - Extended `parses_valid_and_invalid_commands` in `tests/command_tests.rs` (`/refresh`, unexpected args, `/ref` autocomplete).
  - Added `refresh_command_syncs_external_source_pdf_and_imports_annotations` in `tests/pdf_poppler_tests.rs` covering external PDF mutation, SHA-256 sync, stale PNG clearing, outline cache preservation, idempotent re-run, and missing `source_path`.
  - Verified with `cargo test` (**40 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### General Embedded PDF Annotation Detection (`/Squiggly`, Heuristic `/Line` & `/Ink`, `/Rotate`, Diagnostics)

- **Scan report & diagnostics (`src/pdf/mod.rs`, `src/pdf/annotations.rs`, `src/pdf/poppler.rs`):**
  - Added `AnnotationScanReport { annotations, unhandled_subtypes, warning }` and `PdfBackend::extract_annotations_report()`.
  - Stopped silently swallowing `lopdf::Document::load()` errors — surfaces non-fatal parse warnings in `/refresh` and attempts `doc.decrypt("")` for empty-password encrypted PDFs.
  - Dereferences indirect `/Subtype` objects and counts unhandled non-`/Link`, non-`/Popup` subtypes in `unhandled_subtypes` so `/refresh` reports e.g. `(seen: 1 FreeText)`.
- **Broader subtype & geometry support (`src/pdf/annotations.rs`):**
  - Added `/Squiggly` alongside `/Underline` and `/Highlight`.
  - Added heuristic horizontal underline detection for `/Line` (`line_endpoints_to_underline_rect`: `dx >= 0.02`, `dy <= max(dx * 0.15, 0.015)`) and `/Ink` (`ink_stroke_to_underline_rect`: `dx >= 0.02`, `dy <= max(dx * 0.20, 0.018)`).
  - Added inherited page `/Rotate` (`0`/`90`/`180`/`270`) support via `resolve_page_rotation()` and `pdf_point_to_norm()`.
- **Baseline-aware text fallback & `/refresh` feedback (`src/app.rs`):**
  - Updated `extract_text_for_rects()` to extend the vertical match window upward (`Y_TOP_PAD_THIN = 0.028`) for thin strokes or `"Underline" | "Squiggly" | "Line" | "Ink"` and select the closest line sitting right above the stroke.
  - Added `import_embedded_pdf_annotations_report()` and surfaced `warning` / `seen: ...` diagnostics in `refresh_active_pdf_annotations()` when 0 new annotations are imported.
- **Tests & Verification:**
  - Added `advanced_annotations_rotate_squiggly_line_ink_baseline_and_diagnostics` in `tests/pdf_poppler_tests.rs` (testing rotation math, `/Line` & `/Ink` acceptance/rejection, thin-baseline text fallback, real `lopdf`-generated PDF with indirect `/Subtype /Squiggly`, horizontal `/Line`, horizontal/vertical `/Ink`, `/FreeText`, and corrupt PDF warning).
  - Verified with `cargo test` (**41 passed, 0 failed, 0 warnings**) and `cargo build --release` (**0 warnings**).

### Remote Sync Indicator Placement & Color

- Placed `[Local]` / `[Syncing]` / `[GDrive]` directly next to the mode badge (e.g., `NORMAL`) in `render_status_bar` (`src/ui/command_bar.rs`), removing it from the `Command` box top border.
- Changed `[GDrive]` (`SyncStatus::Synced`) foreground color to `Color::Green` (bold), keeping `Gray` (`Unauthenticated`), `Red` (`Offline`), and `Yellow` (`Syncing`).
- Updated `renders_remote_sync_indicator_states` in `tests/ui_tests.rs` to verify position directly after `NORMAL`, color, and bold modifier.

### Soft-Wrapping Underlined Quotes & Normal-Mode Deletion

- **Soft-wrapping in `render_chapter_editor()` (`src/ui/editor.rs`):**
  - Added `wrap_line_ranges()` to wrap long lines at word boundaries (falling back to character boundaries for long tokens/URLs) within `sections[0].width - gutter_width`, keeping the relative line-number gutter on the first visual row and blank padding on continuation rows.
  - Preserved Visual selection highlighting across wrapped rows, switched vertical scrolling to visual rows, and updated cursor placement to exact wrapped `(screen_x, screen_y)` coordinates.
  - Fixes clipped underlined blockquotes and `copinote://ul/...` links in both the right-panel Note/Chapter editor and the left-bottom `Live Note` panel.
- **Normal-mode deletion (`src/editor.rs`, `src/app.rs`, `src/ui/command_bar.rs`):**
  - Added `pending_d` and `yank_linewise` to `ChapterEditor` with `delete_lines()` (`dd` with counts, linewise `p`/`P`), `delete_word_forward()` (`dw` with counts), and `delete_to_line_end()` (`D`), wired in both `handle_live_note_key` and `handle_right_editor_key`.
  - Added `pending_d` to `App` (with `[d]` status indicator) and wired `dd` in Browser Normal mode to trigger inline `ConfirmDelete` for the selected entity.
- **Tests (`tests/ui_tests.rs`):** Added `chapter_editor_soft_wraps_long_underlined_quote_with_continuation_gutter` and `normal_mode_deletion_dd_dw_d_end_and_browser_dd`.

### Remove `[p.<n>](copinote://ul/<id>)` Line From Underlined Quotes

- Updated `format_underline_quote()` (`src/domain/chapter.rs`) to emit only `> <quote>\n` without the trailing `> — [p.<n>](copinote://ul/<id>)` line.
- Added `normalize_blockquote_text()`, `count_underline_quote_refs()`, `contains_underline_quote()`, and `remove_underline_quote()` (re-exported in `src/domain/mod.rs`).
- Updated `append_underline_to_chapter_if_missing()` (`src/app.rs`) to deduplicate by normalized blockquote text as well as legacy `copinote://ul/<id>` links.
- Updated `Repository::find_underline_references()` and `Repository::delete_underline()` (`src/storage/repo.rs`) to fall back to matching blockquote text when no legacy link exists.
- Added `App::find_underline_id_for_line()` (`src/app.rs`) so `Enter` on a quote line in `Live Note` or chapter editor still jumps to the PDF page and highlights the underline.
- Updated `tests/annotation_tests.rs`, `tests/pdf_poppler_tests.rs`, `tests/storage_tests.rs`, and `tests/ui_tests.rs`.

### Live Note Read-Only (`NORMAL`), `/edit` Vim Badges, and Inline Search (`f`/`F`)

- **Read-only `Live Note` during `/open` (`src/app.rs`, `src/ui/mod.rs`, `src/ui/editor.rs`, `src/ui/command_bar.rs`, `src/main.rs`):**
  - Restricted `handle_live_note_key()` to `j`/`k` (`Up`/`Down` with counts), `Tab`, `/`, `:`, and `Esc` (removed `i` and all edit/visual/motion keys; editing is via `/edit`).
  - Displayed `NORMAL` (`Cyan` badge and border) with no edit cursor in `Live Note`.
- **Restored `/edit` Vim badges (`src/ui/command_bar.rs`, `src/ui/editor.rs`):**
  - Restored `VIM NORMAL` (`Magenta`), `VIM INSERT` (`Green`), `VIM VISUAL`, and `VIM V-BLOCK` for `/edit` right-panel `Chapter` and `Note` editors (also fixed `Note` visual badge lookup in `command_bar.rs`).
- **Inline search inside `/edit` (`src/editor.rs`, `src/app.rs`, `src/ui/editor.rs`):**
  - Added `search_input`, `search_query`, `search_forward`, `start_search()`, `search_matches_in_line()`, `find_next_match()`, and `clear_search()` on `ChapterEditor`.
  - Wired `f` (forward) / `F` (backward) search prompt, `Enter` jump (wrapping), `n`/`N` repeat, `Esc` clear, and yellow match highlighting (preserving wrapped lines).
- **Tests:** Updated `open_pdf_shows_live_note_with_normal_insert_and_i_enters_pdf_insert_mode` (`tests/annotation_tests.rs`) and added `chapter_editor_inline_search_f_forward_f_backward_and_highlights` (`tests/ui_tests.rs`).

### Global Note-Content Search (`/` during `/edit`)

- Added `global_search_only`, `FuzzyMatch::{matched_line, snippet}`, and `App::global_note_matches()` (`src/app.rs`) scanning all standalone/nested notes and DOM chapter `.md` files case-insensitively by content line.
- Pressing `/` inside `/edit` (`RightEditor::Chapter` / `RightEditor::Note`, Normal mode) opens `Mode::FuzzySearch` in global note search mode (` SEARCH ` badge, `Global Note Search` prompt, snippet with line number `:N`), while keeping `ff` fuzzy search untouched.
- Selecting a result with `Enter` expands parent nodes, opens `/edit` on the target note/chapter, jumps cursor directly to the matched line/column, and sets `search_query` for highlighting and `n`/`N` navigation.
- Updated `refresh_targets_focused_chapter_editor_and_reloads_clean_buffer` (`tests/annotation_tests.rs`) to invoke `/refresh` via `handlers::execute_raw`, and added `slash_during_edit_opens_global_note_search_and_jumps_to_line` (`tests/ui_tests.rs`).

### Red Underlines & Removed Selected-Line Background Outside Browser

- Changed default underline color to `"red"` in `src/app.rs` and `src/pdf/annotations.rs`.
- Updated `paint_underlines()` and `color_from_name()` fallback (`src/pdf/overlay.rs`) to render all underlines in red (`Rgba([220, 60, 60, 255])`) and active underlines in brighter/thicker red (`Rgba([255, 50, 50, 255])`).
- Removed `Color::DarkGray` selected-line background from `render_chapter_editor()`, `render_dom_editor()`, and `render_project_editor()` (`src/ui/editor.rs`), keeping `src/ui/browser.rs` untouched.
- Updated `overlay_draws_underline_pixels_at_scaled_coordinates` (`tests/pdf_poppler_tests.rs`) and added background assertion in `chapter_editor_soft_wraps_long_underlined_quote_with_continuation_gutter` (`tests/ui_tests.rs`).

### Re-attach Right Panel on Exit From `/edit` Note or Chapter

- Added `last_opened_chapter: Option<(String, String, String)>` on `App` (`src/app.rs`), updated in `open_dom_pdf()` and `open_chapter_in_pdf()` (also keeping `live_note` synced to the opened chapter).
- Updated `force_close_right_panel()` so exiting `RightEditor::Chapter` or `RightEditor::Note` (`:q`, `:wq`, `:q!`, `Esc`):
  1. Re-attaches the right panel to `last_opened_chapter`'s PDF view (preserving the current page if already loaded and reloading `live_note` from disk).
  2. Otherwise, when exiting a `RightEditor::Chapter`, calls `open_chapter_in_pdf()` to open the chapter's attached PDF.
  3. Otherwise (standalone/nested `Note` with no opened chapter, or closing PDF viewer/Project/DOM directly), closes to `RightPanelView::Hidden`.
- Added `exiting_note_or_chapter_edit_restores_last_opened_chapter_or_attached_pdf` in `tests/command_tests.rs`.

### Live Note Selected-Line Background

- Restored `Color::DarkGray` background (with `Color::White` foreground) on the currently selected line in `render_chapter_editor()` (`src/ui/editor.rs`) when `is_live_note == true`, padded to full `content_width` after the line-number gutter (gutter itself stays unhighlighted).
- `/edit` right-panel editors (`Chapter`, `Note`, `Dom`, `Project`) remain without a selected-line background.
- Extended `chapter_editor_soft_wraps_long_underlined_quote_with_continuation_gutter` in `tests/ui_tests.rs`.

### PDF Visual-Mode Undo (`d`)

- Added `App::remove_underlines_in_selection()` (`src/app.rs`) wired to `d` when `viewer.annotate.visual_anchor.is_some()`.
- Removes any annotations on the current page overlapping the visual selection (with `0.015` vertical tolerance for thin baseline strokes), staged in memory (`pending_annotations`, `dirty = true`).
- Updated `save_pending_pdf_annotations()` to strip chapter quotes / legacy `copinote://ul/<id>` links for annotations removed since the last save; `:q!` discards staged removals cleanly.
- Updated PDF annotate status bar hint (`src/ui/command_bar.rs`) and added `pdf_visual_d_undoes_overlapping_annotations_staged_and_persisted` (`tests/annotation_tests.rs`).

### Browser Lock on Chapter `Enter`

- Added `browser_locked: bool` on `App` (`src/app.rs`), cleared in `force_close_right_panel()` when closing to `Hidden`.
- Pressing `Enter` on a chapter inside Browser (`expand_or_open_current()`) opens the chapter PDF, sets `browser_locked = true`, and focuses `Focus::RightPanel`.
- While `browser_locked` is `true`, `Tab` toggles strictly between `Focus::RightPanel` (PDF viewer) and `Focus::LiveNote` (live preview), skipping `Focus::Browser`.
- Pressing `Esc` from `RightPanel` or `LiveNote` (with no pending count/prefix) unlocks (`browser_locked = false`) and focuses `Focus::Browser` without closing the right panel; a second `Esc` from `Browser` closes it normally.
- Displayed `" Browser (Locked) "` in `src/ui/browser.rs` while locked, and added `enter_on_chapter_locks_browser_tab_toggles_live_and_pdf_esc_returns_to_browser` in `tests/navigation_tests.rs`.
