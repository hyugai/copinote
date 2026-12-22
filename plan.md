# AGENTS
- do NOT modify this file
- export implementation changes/updates to `implementation.md`
- always propose plan/fixes and wait for explicit approval

# expected features
- hierarchical structure with below entities
    - project
    - pdf 
        - chapters as separate markdown files
            - contain underlined texts only from user
            - logical link to respective chapter

- CRUD operations via `/<command>` (press / to enter `Command mode` + input component at the bottom + `copitask` as for UI/UX)
    - create
        - /project
        - /pdf 
            - choose a pdf file via file browser
            - parse pdf entity
    - read
        - /open
            - effective for `pdf`
            - split into 2 panels
                - left: 
                    - browser
                - right: pdf viewer with Vim-style
                    - rendered images
                    - scrolling
                    - underline
    - delete
        - /del
            - effective for any currently selected entity
    - update
        - /edit
            - effective for any currently selected entity
            - right panel 

- storage
    - local
        - $XDG_HOME/copinote

# expected UI/UX
- Vim style
    - effective
        - app
        - left/right panel
    - mode
        - Normal
            - browsing with j/k movement
            - relative line number with <number>j/k movement
                - the current line number should be highlighted, left-indented (not in the same line number column of the other lines)

            - use :w to save

            - w/b movement
                - only for pdf viewer

        - Command
            - bottom input box

        - Visual
            - select
            - block
            - delete

# expected techstack
- TUI
    - Ratatui
