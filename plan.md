# AGENTS
- do NOT modify this file
- export implementation changes/updates to `implementation.md`
- always propose plan/fixes and wait for explicit approval

# expected features
- hierarchical structure with below entities
    - project
    - DOM
        - metadata as a directory:
            - pdf file itself
            - chapters as separate markdown files
                - press <Enter> on chapter md file help go to that chapter in pdf file
                - annotation 
                    - clear separation (sections, subsections, paragraph)

- CRUD operations via `/<command>` (press / to enter `Command mode` + input component at the bottom + `copitask` as for UI/UX)
    - create
        - /project
        - /pdf 
            - open a external file explorer (like dolphin, or default one of system)
            - extract pdf file to DOM
    - read
        - /open
            - effective for pdf files only
            - read-only mode
            - split into 2 panels
                - left: 
                    - browser (project and DOM)
                    - live preview
                - right: live pdf file with following features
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
    - tests
        - create repo-root/.copinote/ dir for testing first

# expected UI/UX
- Vim style
    - apply both app, left and right panel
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

# tests
