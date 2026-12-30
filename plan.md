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
        - inline suggestion + popup right above the `bottom component`
            - effective for: 
                - /project, /pdf, /note
            - cycle options with Tab/Shift-Tab 
            - Enter to confirm the selection
            - suggest 1 level at a time
    - Read
        - /open
    - Update
        - /refresh
            - effective for:
                - pdf 
                - note linked to a pdf
            - extract underlined texts that are existing or created by external softwares
        - /edit
            - alias `i`
            - effective:
                - note
                - pdf
    - Delete
        - /del
            - effective for:
                - project
                - pdf
                - note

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
            - spawn external editor ($EDITOR=vim)
    - bottom component
        - user's input
- modes: 
    - Normal: Vim-like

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

    - Insert: Vim-like
        - `pdf`
            - underline
    
- focus mode
    - triggered when a pdf is opened
    - left column
        - rendered `note`
    - right column 
        - `pdf`
            - global search 
                - key binding: Ctrl-F
                - iterate by `n`
    - browser 
        - floating window
        - triggered by `ff`, closed by `Esc`
        - fuzzy finding
            - if the focus column is left, only note is changed, otherwise chapter
        - contain notes of that pdf only

- update
    - `copinote update` (manually)
    - popup notification

- auth
    - `copinote auth`: change credentials
    - auto log-out and sign-in

- save point
    - save where user left for each chapter

- icons
    - pdf    
        - open: 
        - close: 
    - chapter: 󰚟
    - section: 
        - without sub-sections: 
        - with sub-sections: 
    - sub-section: 󰘍
                
# expected techstack
- TUI
    - Ratatui
