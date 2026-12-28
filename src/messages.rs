//! What the errors say to the user.

use crate::command_line::ParseError;
use crate::fsops::FsError;
use crate::git::Refusal;
use crate::pnpm;
use crate::vpath::PathError;
use std::fmt::{Display, Formatter, Result};
use std::io;

/// Windows describes errors in its own language, so only the English name and the code are used.
pub fn io_error(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(code) => format!("Windows error {code}: {}.", e.kind()),
        None => e.to_string(),
    }
}

impl Display for PathError {
    fn fmt(&self, f: &mut Formatter) -> Result {
        f.write_str(match self {
            PathError::Outside => "That path is outside this computer.",
            PathError::Unc => "Network paths are not available here.",
            PathError::OtherDrive => "Only drive C: exists here.",
            PathError::Device => "That name is reserved by Windows.",
            PathError::Stream => "Names cannot contain ':'.",
            PathError::InvalidName => "That name is not valid.",
            PathError::Link => "Links are not followed here.",
            PathError::Io(kind) => return kind.fmt(f),
        })
    }
}

impl Display for FsError {
    fn fmt(&self, f: &mut Formatter) -> Result {
        f.write_str(match self {
            FsError::Path(e) => return e.fmt(f),
            FsError::Io(e) => return f.write_str(&io_error(e)),
            FsError::Root => "C:\\ itself cannot be changed.",
            FsError::NotFound => "The file or folder does not exist.",
            FsError::NotEmpty => {
                "The folder is not empty. Use rmdir /s to delete it with its contents."
            }
            FsError::IsFolder => "That is a folder.",
            FsError::NotFolder => "That is not a folder.",
            FsError::Exists => "Something with that name already exists.",
            FsError::IntoItself => "A folder cannot be placed inside itself.",
            FsError::GitInternal => "Only Git may write inside .git.",
            FsError::Binary => "This is not a text file.",
            FsError::Cancelled => "Cancelled.",
        })
    }
}

impl Display for ParseError {
    fn fmt(&self, f: &mut Formatter) -> Result {
        match self {
            ParseError::UnclosedQuote => f.write_str("A quote is not closed."),
            ParseError::Unsupported(c) => write!(f, "'{c}' is not supported here."),
            ParseError::BadRedirect => f.write_str("Write one file name after > or >>."),
        }
    }
}

impl Display for Refusal {
    fn fmt(&self, f: &mut Formatter) -> Result {
        match self {
            Refusal::NoSubcommand => {
                f.write_str("Usage: git clone | status | log | diff | branch | checkout | pull")
            }
            Refusal::Subcommand(s) => write!(
                f,
                "git {s}: not available. Try clone, status, log, diff, branch, checkout or pull."
            ),
            Refusal::Flag(flag) => write!(f, "{flag}: this option is not allowed."),
            Refusal::MissingValue(flag) => write!(f, "{flag}: needs a valid value."),
            Refusal::Url => f.write_str("Only public https:// repositories can be cloned."),
            Refusal::Argument(a) => write!(f, "{a}: this argument is not allowed."),
        }
    }
}

impl Display for pnpm::Refusal {
    fn fmt(&self, f: &mut Formatter) -> Result {
        match self {
            pnpm::Refusal::Command => {
                f.write_str("Usage: pnpm install | start | dev | build | test | run <script>")
            }
            pnpm::Refusal::MissingScript => f.write_str("Usage: pnpm run <script>"),
            pnpm::Refusal::Argument(a) => write!(f, "{a}: this argument is not allowed."),
        }
    }
}

impl Display for pnpm::RunError {
    fn fmt(&self, f: &mut Formatter) -> Result {
        f.write_str(match self {
            pnpm::RunError::Missing(pnpm::Missing::Node) => {
                "Node.js is not installed on this PC. Get it at https://nodejs.org"
            }
            pnpm::RunError::Missing(pnpm::Missing::Pnpm) => {
                "pnpm is not installed on this PC. To install it, run this in a Windows terminal: \
                 npm install --global pnpm"
            }
            pnpm::RunError::NoProject => "There is no package.json in this folder.",
            pnpm::RunError::Fs(e) => return e.fmt(f),
            pnpm::RunError::Io(e) => return f.write_str(&io_error(e)),
            pnpm::RunError::Failed => "pnpm reported an error.",
            pnpm::RunError::Cancelled => "Stopped.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_errors_are_in_english_whatever_the_system_language() {
        let e = io::Error::from_raw_os_error(5);
        assert_eq!(io_error(&e), "Windows error 5: permission denied.");
        assert_eq!(io_error(&io::Error::other("why")), "why");
    }
}
