pub mod handlers;

use thiserror::Error;

pub const COMMAND_SPECS: &[(&str, &str)] = &[
    ("project <name>", "Create a new project"),
    ("pdf [start-dir]", "Open external file explorer to pick a PDF"),
    ("open [pdf-path]", "Open PDF in read-only view (creates/reuses DOM)"),
    ("edit", "Edit selected entity in right panel"),
    ("chapter <title>", "Add a new chapter markdown file"),
    ("del", "Delete selected entity (or active underline)"),
    ("w", "Save active right-panel editor"),
    ("help", "Toggle keybindings & command help"),
    ("q", "Quit copinote"),
];

/// Returns matching `(usage, description)` entries for the current Command mode prefix.
pub fn suggest_commands(input: &str) -> Vec<(&'static str, &'static str)> {
    let prefix = input.trim_start().strip_prefix('/').unwrap_or(input.trim_start());
    let cmd_part = prefix.split_whitespace().next().unwrap_or("");
    COMMAND_SPECS
        .iter()
        .copied()
        .filter(|(usage, _)| {
            cmd_part.is_empty()
                || usage
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .starts_with(cmd_part)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Project { name: String },
    Pdf { start_dir: Option<String> },
    Open { path: Option<String> },
    Edit,
    Chapter { title: String },
    Del,
    Write,
    Quit,
    Help,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CommandError {
    #[error("empty command")]
    Empty,
    #[error("unknown command: /{0}")]
    Unknown(String),
    #[error("missing argument for /{command}: expected {expected}")]
    MissingArg {
        command: &'static str,
        expected: &'static str,
    },
    #[error("unexpected argument for /{command}: {arg}")]
    UnexpectedArg { command: &'static str, arg: String },
}

/// Parses a command string entered in Command mode (with or without a leading `/`).
pub fn parse_command(input: &str) -> Result<Command, CommandError> {
    let trimmed = input.trim();
    let stripped = trimmed.strip_prefix('/').unwrap_or(trimmed).trim();
    if stripped.is_empty() {
        return Err(CommandError::Empty);
    }

    let (cmd, rest) = match stripped.split_once(char::is_whitespace) {
        Some((c, r)) => (c, r.trim()),
        None => (stripped, ""),
    };

    match cmd {
        "project" => {
            if rest.is_empty() {
                Err(CommandError::MissingArg {
                    command: "project",
                    expected: "<name>",
                })
            } else {
                Ok(Command::Project {
                    name: rest.to_owned(),
                })
            }
        }
        "pdf" => Ok(Command::Pdf {
            start_dir: if rest.is_empty() {
                None
            } else {
                Some(rest.to_owned())
            },
        }),
        "open" => Ok(Command::Open {
            path: if rest.is_empty() {
                None
            } else {
                Some(rest.to_owned())
            },
        }),
        "edit" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "edit",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Edit)
        }
        "chapter" => {
            if rest.is_empty() {
                Err(CommandError::MissingArg {
                    command: "chapter",
                    expected: "<title>",
                })
            } else {
                Ok(Command::Chapter {
                    title: rest.to_owned(),
                })
            }
        }
        "del" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "del",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Del)
        }
        "w" | "write" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "w",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Write)
        }
        "q" | "quit" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "q",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Quit)
        }
        "help" | "h" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "help",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Help)
        }
        other => Err(CommandError::Unknown(other.to_owned())),
    }
}
