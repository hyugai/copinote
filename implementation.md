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
