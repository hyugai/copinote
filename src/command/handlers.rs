use crate::app::{App, PendingDelete, StatusLevel};
use crate::command::{Command, parse_command};

/// Parses and executes a raw command line from Command mode.
pub fn execute_raw(app: &mut App, input: &str) {
    match parse_command(input) {
        Ok(cmd) => execute(app, cmd),
        Err(err) => app.set_status(StatusLevel::Error, err.to_string()),
    }
}

/// Dispatches a parsed command against the application state.
pub fn execute(app: &mut App, cmd: Command) {
    match cmd {
        Command::Project { name } => match app.repo().create_project(&name, "") {
            Ok(project) => {
                let slug = project.slug.clone();
                if let Err(err) = app.reload_tree() {
                    app.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                    return;
                }
                app.select_project(&slug);
                app.set_status(
                    StatusLevel::Info,
                    format!("Created project '{}' ({})", project.name, slug),
                );
            }
            Err(err) => app.set_status(StatusLevel::Error, err.to_string()),
        },
        Command::Chapter { title } => {
            let Some((project_slug, dom_slug)) = app.selected_dom_context() else {
                app.set_status(
                    StatusLevel::Error,
                    "Select a DOM, PDF, or chapter before running /chapter",
                );
                return;
            };
            match app.repo().create_chapter(&project_slug, &dom_slug, &title) {
                Ok(chapter) => {
                    app.expand_dom(&project_slug, &dom_slug);
                    if let Err(err) = app.reload_tree() {
                        app.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                        return;
                    }
                    app.select_chapter(&project_slug, &dom_slug, &chapter.rel_path);
                    app.set_status(
                        StatusLevel::Info,
                        format!("Created chapter {}", chapter.rel_path),
                    );
                }
                Err(err) => app.set_status(StatusLevel::Error, err.to_string()),
            }
        }
        Command::Pdf { start_dir } => {
            app.pick_and_open_pdf(start_dir.as_deref());
        }
        Command::Open { path } => match path {
            Some(pdf_path) => {
                app.open_pdf_path(&pdf_path);
            }
            None => {
                if let Some((project_slug, dom_slug)) = app.selected_dom_context() {
                    app.open_dom_pdf(&project_slug, &dom_slug);
                } else {
                    app.set_status(
                        StatusLevel::Error,
                        "Select a DOM/PDF or provide /open <pdf-path>",
                    );
                }
            }
        },
        Command::Edit => {
            app.edit_selected_entity();
        }
        Command::Del => {
            // In PDF annotate mode with an active underline selected, delete that underline
            // (with warning if any chapter Markdown file references it).
            if let Some(pending) = app.pending_delete_for_active_underline() {
                app.open_confirm_delete(pending);
                return;
            }
            let Some(entity) = app.selected_entity() else {
                app.set_status(StatusLevel::Error, "No entity selected to delete");
                return;
            };
            let pending = PendingDelete::from_entity(entity);
            app.open_confirm_delete(pending);
        }
        Command::Write => {
            app.save_active_editor();
        }
        Command::Quit => {
            app.request_quit();
        }
        Command::Help => {
            app.toggle_help();
        }
    }
}
