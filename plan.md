# AGENTS
- do NOT modify this file
- export implementation updates to `implementation.md`
- always propose plan/fixes and wait for explicit approval

# expected features
- hierarchical structure with below entities
    - project can be nested under another project
        - pop-up window
            - minimalism
        - inline suggestion
            - show only the matching name (no placeholders)
            - Tab/Shift-Tab: moving backward/forward

    - project
        - note
            - markdown file
            - independent or nested under another note
        - pdf 
            - chapters as notes
                - name format: <lowercase-dashed-name>
                - content: texts underlined by user
                - logical link to chapter

- CRUD operations via `/<command>` (press / to enter `Command mode` + input component at the bottom + `copitask` as for UI/UX)
    - create
        - /project
        - /pdf 
            - choose a pdf file via file browser
            - parse pdf
        - /note
            - effective for projects, notes
    - read
        - /open
            - effective
                - pdf
            - split into 2 panels
                - left:
                    - live note
                        - support Normal, Insert mode
                    - file browser
                - right: pdf viewer with Vim-style
                    - rendered images
                    - scrolling
                    - underline
    - delete
        - /del
            - effective for any currently selected entity
    - update
        - /refresh
            - effective
                - pdf 
                - note linked to a pdf
            - extract annotated texts that are existing or created by external softwares
        - /edit
            - alias `i`
            - effective:
                - note
                - pdf

- append `copinote` to PATH

- storage
    - local
        - $XDG_HOME/copinote
        - fallback for remote

    - remote
        - add indicator
            - `[Syncing]`
            - `[GDrive]`
            - `[Local]`
        - Google Drive sign-in
            - prompt user to fill credentials
        - implicit auto-sync

# expected UI/UX
- Vim style
    - mode
        - Normal
            - browsing with j/k movement
            - relative line number with <number>j/k movement
                - the current line number should be highlighted, left-indented (not in the same line number column of the other lines)

            - :w to save
                - effective for pdf, note

            - w/b movement
                - effective for pdf (right panel), note

            - `pdf`
                - restricted to j/k, up/down movements

            - deletion
            - inline and global search
                - effective for note

        - Command
            - triggered by only the `/`
            - bottom input box

        - Visual
            - select
            - block
            - delete
            - undo
                - effective for pdf
                - delete any annotations if they exist under selection

        - Insert
            - effective for
                - note
                    - Vim-like Insert mode
                - pdf
                    - underline

- focus mode
    - triggered when a pdf is open
    - left column is live note
    - right column is opened pdf
    - the browser is now a floating window
        - triggered by ff, closed by Esc
            - ff triggers fuzzy finding
                - if the focus column is left, only note is changed, otherwise chapter
        - contain notes of that pdf only
    - content searching
        - triggered by Ctrl-F
        - fuzzy finding

- /edit enter modes for that entity
    - Vim Normal
    - Vim Insert

- use `copinote update` to update the app

- save point
    - save where user left for each chapter

# expected techstack
- TUI
    - Ratatui
