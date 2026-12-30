//! What the errors say to the user.

use crate::archive::ArchiveError;
use crate::command_line::ParseError;
use crate::fsops::FsError;
use crate::git::Refusal;
use crate::network::NetError;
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
            ParseError::BadRedirect => {
                f.write_str("Write one file name after > or >>, at the end.")
            }
            ParseError::MissingCommand => {
                f.write_str("A command is missing before or after | or &&.")
            }
            ParseError::TooLong => f.write_str("The line is too long."),
        }
    }
}

impl Display for ArchiveError {
    fn fmt(&self, f: &mut Formatter) -> Result {
        f.write_str(match self {
            ArchiveError::Fs(e) => return e.fmt(f),
            ArchiveError::Name(name) => {
                return write!(f, "Refused: \"{}\" is not a safe name.", shown(name));
            }
            ArchiveError::Link(name) => {
                return write!(
                    f,
                    "Refused: \"{}\" is a link or a special file.",
                    shown(name)
                );
            }
            ArchiveError::Damaged => {
                "The archive is damaged, or not a zip file that PoofPC can read."
            }
            ArchiveError::Encrypted => "Archives with a password are not supported.",
            ArchiveError::TooMany => "Refused: too many files. The limit is 50,000.",
            ArchiveError::TooLarge => {
                "Refused: too large. The limit is 1 GB for an archive and 2 GB for its contents."
            }
            ArchiveError::Bomb => "Refused: it looks like a zip bomb.",
            ArchiveError::DiskFull => "There is not enough free space on the disk.",
        })
    }
}

/// A name from outside, without anything that could disturb the message.
fn shown(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(80).collect()
}

impl Display for NetError {
    fn fmt(&self, f: &mut Formatter) -> Result {
        f.write_str(match self {
            NetError::Url => "Only http and https addresses without a user name can be opened.",
            NetError::Host => {
                "Write a public name such as example.com. Local names are not shown here."
            }
            NetError::Private => "Addresses of private networks are not shown here.",
            NetError::NotFound => "The name was not found.",
            NetError::NoConnection => "The server could not be reached.",
            NetError::Timeout => "The server did not answer in time.",
            NetError::Secure => "The server's certificate is not trusted.",
            NetError::TooLarge(limit) => {
                return write!(f, "Stopped: it is larger than {} MB.", limit >> 20);
            }
            NetError::Cancelled => "Cancelled.",
            NetError::Fs(e) => return e.fmt(f),
            NetError::Other(code) => return write!(f, "The network reported error {code}."),
        })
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
