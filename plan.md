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
                - annotation 
                    - clear separation (sections, subsections, paragraph)

- CRUD operations via `/<command>` (press / to enter `Command mode` + input component at the bottom + `copitask` as for UI/UX)
    - create
        - /project
        - /pdf 
            - open a external file explorer (like dolphin, or default of system)
    - read
        - /open
            - turn a pdf file to DOM object (use new if it's not existing) 
            - effective for pdf files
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
    - Normal mode
        - browsing with j/k movement
        - relative line number with <number>j/k movement
            - the current line number should be highlighted, left-indented (not in the same line number column of the other lines)
    - Command mode
        - bottom input box

# expected techstack
- TUI
    - Ratatui

# tests
