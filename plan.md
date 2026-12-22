# AGENTS
- do NOT modify this file
- export implementation changes/updates to `implementation.md`
- always propose plan/fixes and wait for explicit approval

# expected features
- hierarchical structure with below entities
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

- when press Enter on a chapter inside browser, the browser should be blocked. Tab only switches between live preview and pdf viewer, Esc will help focus back to only the browser

- /edit enter modes for that entity
    - Vim Normal
    - Vim Insert

# expected techstack
- TUI
    - Ratatui
