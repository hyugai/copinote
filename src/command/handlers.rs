use crate::app::{App, PendingDelete, StatusLevel};
use crate::command::{Command, parse_command};

/// Parses and executes a raw command line from Command mode (`/...` or `:...`).
pub fn execute_raw(app: &mut App, input: &str) {
    if input.trim_start().starts_with(':') {
        execute_ex(app, input);
        return;
    }
    match parse_command(input) {
        Ok(cmd) => execute(app, cmd),
        Err(err) => app.set_status(StatusLevel::Error, err.to_string()),
    }
}

/// Executes Vim ex-commands (`:w`, `:q`, `:q!`, `:wq`).
pub fn execute_ex(app: &mut App, input: &str) {
    let cmd = input.trim().strip_prefix(':').unwrap_or(input.trim()).trim();
    match cmd {
        "" => {}
        "w" => {
            app.save_active_editor();
        }
        "q" => {
            if app.is_pdf_annotating() && !app.is_editing_in_focus_mode() {
                if app.has_dirty_pdf() {
                    app.set_status(
                        StatusLevel::Error,
                        "No write since last change (add ! to override)",
                    );
                } else {
                    app.exit_pdf_annotate_mode(false);
                }
            } else if app.active_editor.is_some() || app.has_dirty_pdf() {
                if app.is_dirty() {
                    app.set_status(
                        StatusLevel::Error,
                        "No write since last change (add ! to override)",
                    );
                } else {
                    app.close_right_panel();
                }
            } else {
                app.set_status(StatusLevel::Info, "q: exit");
            }
        }
        "q!" => {
            if app.is_pdf_annotating() && !app.is_editing_in_focus_mode() {
                app.exit_pdf_annotate_mode(true);
                app.set_status(StatusLevel::Info, "Discarded unsaved changes");
            } else if app.active_editor.is_some() || app.has_dirty_pdf() {
                app.force_close_right_panel();
                app.set_status(StatusLevel::Info, "Discarded unsaved changes");
            } else {
                app.set_status(StatusLevel::Info, "q: exit");
            }
        }
        "wq" => {
            if app.is_pdf_annotating() && !app.is_editing_in_focus_mode() {
                if app.has_dirty_pdf() {
                    app.save_pending_pdf_annotations();
                }
                if !app.has_dirty_pdf() {
                    app.exit_pdf_annotate_mode(false);
                }
            } else if app.active_editor.is_some() || app.has_dirty_pdf() {
                app.save_active_editor();
                if !app.is_dirty() {
                    app.close_right_panel();
                }
            } else {
                app.set_status(StatusLevel::Info, "q: exit");
            }
        }
        other => {
            app.set_status(StatusLevel::Error, format!("Unknown ex command: :{other}"));
        }
    }
}

/// Dispatches a parsed command against the application state.
pub fn execute(app: &mut App, cmd: Command) {
    match cmd {
        Command::Project { name } => {
            let segments: Vec<&str> = name.split('/').map(str::trim).collect();
            if segments.is_empty() || segments.iter().any(|s| s.is_empty()) {
                app.set_status(
                    StatusLevel::Error,
                    format!("Invalid project path: '{name}' (expected <name> or <parent>/<child>)"),
                );
                return;
            }
            let (ancestor_raw, leaf_name) = segments.split_at(segments.len() - 1);
            let mut parent_slug: Option<String> = None;
            for seg in ancestor_raw {
                let seg_slug = match crate::domain::slugify(seg) {
                    Ok(s) => s,
                    Err(err) => {
                        app.set_status(StatusLevel::Error, err.to_string());
                        return;
                    }
                };
                match app.repo().load_project(&seg_slug) {
                    Ok(proj) => {
                        if proj.parent.as_deref() != parent_slug.as_deref() {
                            app.set_status(
                                StatusLevel::Error,
                                format!("Parent project mismatch at '{seg_slug}' in '{name}'"),
                            );
                            return;
                        }
                        parent_slug = Some(proj.slug);
                    }
                    Err(err) => {
                        app.set_status(StatusLevel::Error, err.to_string());
                        return;
                    }
                }
            }
            match app
                .repo()
                .create_project_under(leaf_name[0], "", parent_slug.as_deref())
            {
                Ok(project) => {
                    let slug = project.slug.clone();
                    if let Some(ref p_slug) = parent_slug {
                        app.expand_project_ancestors(p_slug);
                    }
                    if let Err(err) = app.reload_tree() {
                        app.set_status(StatusLevel::Error, format!("Reload failed: {err}"));
                        return;
                    }
                    app.select_project(&slug);
                    app.trigger_auto_sync();
                    app.set_status(
                        StatusLevel::Info,
                        format!("Created project '{}' ({})", project.name, slug),
                    );
                }
                Err(err) => app.set_status(StatusLevel::Error, err.to_string()),
            }
        }
        Command::Note { title } => {
            app.create_note(&title);
        }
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
                    app.trigger_auto_sync();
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
            None => match app.selected_entity() {
                Some(crate::app::EntityRef::Pdf {
                    project_slug,
                    dom_slug,
                    ..
                }) => {
                    app.open_dom_pdf(&project_slug, &dom_slug);
                }
                _ => {
                    app.set_status(
                        StatusLevel::Error,
                        "Select a PDF file before running /open",
                    );
                }
            },
        },
        Command::Details => match app.selected_entity() {
            Some(crate::app::EntityRef::Note {
                project_slug,
                rel_path,
                ..
            }) => {
                app.open_note_in_left_panel(&project_slug, &rel_path);
            }
            Some(crate::app::EntityRef::Chapter {
                project_slug,
                dom_slug,
                rel_path,
                ..
            }) => {
                app.open_chapter_in_left_panel(&project_slug, &dom_slug, &rel_path);
            }
            _ => {
                app.set_status(
                    StatusLevel::Error,
                    "Select a note before running /details",
                );
            }
        },
        Command::Refresh => {
            app.refresh_active_pdf_annotations();
        }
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
        Command::Help => {
            app.toggle_help();
        }
    }
}
