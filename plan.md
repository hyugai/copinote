# AGENTS
- do NOT modify this file
- export updates to `implementation.md`
- always propose plan and wait for explicit approval

# expected features
- hierarchical entities
    - project
        - note
            - markdown file
            - `note`
        - pdf 
            - chapter = `note`
                - name: <lowercase-dashed-name>
                - content: user's underlined texts
                - logical link to chapter
            - `note`
        - `project`

- CRUD operations via `/<command>` (press / to enter `Command mode` + input component at the bottom + `copitask` as for UI/UX)
    - Create
        - /project
        - /pdf 
            - open external file browser
            - auto-parse `pdf`
                - if there's no parsed chatpers, use only note named `main`
                - deep parsing but still keep the overall structure clear
        - /note

    - Read
        - /open
            - effective:
                - `pdf`
                    - right panel
        - /details
            - effective:
                - `note`
                    - left panel
    - Update
        - /refresh
            - effective for:
                - pdf 
                - note linked to a pdf
            - extract underlined texts that are existing or created by external softwares
        - /edit
            - effective:
                - `note`
                - `pdf`
    - Delete
        - /del
            - effective:
                - `project`
                - `pdf`
                - `note`

- append `copinote` to PATH

- storage
    - local
        - $XDG_HOME/copinote
        - remote's fallback 

    - remote
        - Google Drive sign-in via:
            - web browser
            - Google Clound Console client's credentials
        - indicator
            - `[Syncing]`
            - `[GDrive]`
            - `[Local]`
        - implicit auto-sync
            - CRUD operations
            - backrground when exitting from app

# expected UI/UX
- layout
    - left panel
        - browser
    - right panel
        - `pdf`:
            - viewer/editor
        - `note`:
            - spawn external editor ($EDITOR=vim) inside panel
    - bottom component
        - user's input
        - inline suggestion + popup right above the `bottom component`
            - effective for: 
                - /project, /pdf, /note
            - cycle options with Tab/Shift-Tab 
            - Enter to confirm the selection
            - suggest 1 level at a time
- modes: 
    - Normal: Vim-like
        - copy 
        - paste
            - `pdf` 
                - `project`: nested task
                - `note`: nested task
        - delete

    - Command
        - only triggered by the `/`
        - bottom component
        - inline suggestion
            - Tab/Shift-Tab: moving backward/forward
            - Enter to approve

    - Visual: Vim-like
        - `pdf`
            - key binding: `x`
            - remote annotation
        - copy 
        - paste
            - `pdf` 
                - `project`: nested task
                - `note`: nested task
        - delete

    - Insert: Vim-like
        - `pdf`
            - underline
    
- fuzzy finder
    - adapt to:
        - `browser`
        - `note`
            - find notes under same `pdf`
        - `pdf`
            - global search
            - iterate matches by `n`

- update
    - `copinote update` (manually)
    - popup notification

- auth
    - `copinote auth`: change credentials
    - auto log-out and sign-in

- save point
    - save where user left for each chapter

- icons
    - pdf:
        - open: 
        - close: 
    - chapter: 󰚟
    - section: 
        - without sub-sections: 
        - with sub-sections: 
    - sub-section: 󰘍
    - note: 
        - with nested notes: 
        - without nested notes: 
                
# expected techstack
- TUI
    - Ratatui
