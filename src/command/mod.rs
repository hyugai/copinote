pub mod handlers;

use thiserror::Error;

pub const COMMAND_SPECS: &[(&str, &str)] = &[
    ("project", "Create root or nested project"),
    ("note", "Create a note under project or selected note"),
    ("pdf", "Open external file explorer to pick a PDF"),
    ("open", "Open PDF in right panel"),
    ("details", "Show note in left panel"),
    ("refresh", "Sync & detect external PDF underlines/highlights"),
    ("edit", "Edit selected note or PDF"),
    ("chapter", "Add a new chapter note to selected PDF"),
    ("del", "Delete selected entity (or active underline)"),
    ("help", "Toggle keybindings & command help"),
];

/// Returns matching `(usage, description)` entries for the current Command mode prefix,
/// ordered with the longest matching command first when a prefix is typed.
pub fn suggest_commands(input: &str) -> Vec<(&'static str, &'static str)> {
    let trimmed = input.trim_start();
    let prefix = trimmed.strip_prefix('/').unwrap_or(trimmed);
    let cmd_part = prefix
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut matches: Vec<(&'static str, &'static str)> = COMMAND_SPECS
        .iter()
        .copied()
        .filter(|(usage, _)| {
            cmd_part.is_empty()
                || usage
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .starts_with(&cmd_part)
        })
        .collect();
    if !cmd_part.is_empty() {
        matches.sort_by_key(|(usage, _)| {
            std::cmp::Reverse(usage.split_whitespace().next().unwrap_or("").len())
        });
    }
    matches
}

/// Returns the longest matching command name (without leading `/`) when `input` is an
/// incomplete `/prefix` (at least one character after `/` and no trailing whitespace/arguments).
pub fn autocomplete_candidate(input: &str) -> Option<&'static str> {
    let trimmed = input.trim_start();
    let Some(prefix) = trimmed.strip_prefix('/') else {
        return None;
    };
    if prefix.is_empty() || prefix.contains(char::is_whitespace) {
        return None;
    }
    let token = prefix.to_ascii_lowercase();
    let (usage, _) = *suggest_commands(&token).first()?;
    let cmd_name = usage.split_whitespace().next().unwrap_or("");
    if !cmd_name.is_empty() && token != cmd_name {
        Some(cmd_name)
    } else {
        None
    }
}

/// Returns whether the named command accepts arguments (used to append a trailing space).
pub fn command_takes_args(cmd_name: &str) -> bool {
    matches!(cmd_name, "project" | "note" | "pdf" | "open" | "chapter")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Project { name: String },
    Note { title: String },
    Pdf { start_dir: Option<String> },
    Open { path: Option<String> },
    Details,
    Refresh,
    Edit,
    Chapter { title: String },
    Del,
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
        "note" => {
            if rest.is_empty() {
                Err(CommandError::MissingArg {
                    command: "note",
                    expected: "<title>",
                })
            } else {
                Ok(Command::Note {
                    title: rest.to_owned(),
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
        "details" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "details",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Details)
        }
        "refresh" => {
            if !rest.is_empty() {
                return Err(CommandError::UnexpectedArg {
                    command: "refresh",
                    arg: rest.to_owned(),
                });
            }
            Ok(Command::Refresh)
        }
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
