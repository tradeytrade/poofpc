//! The single place where user-typed paths become real paths.

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{fmt, fs, io};

/// A folder or file as the user sees it: components below `C:\`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VPath(Vec<String>);

impl fmt::Display for VPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "C:\\{}", self.0.join("\\"))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    Outside,
    Unc,
    OtherDrive,
    Device,
    Stream,
    InvalidName,
    Link,
    Io(io::ErrorKind),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Resolved {
    pub virt: VPath,
    pub real: PathBuf,
}

/// Turns user input into a path inside `files_root`, or rejects it.
///
/// `..` is resolved on the text alone, which is sound because links are never accepted.
pub fn resolve(files_root: &Path, cwd: &VPath, input: &str) -> Result<Resolved, PathError> {
    let is_sep = |c| c == '\\' || c == '/';
    let mut rest = input;
    let mut parts = cwd.0.clone();

    if rest.starts_with(is_sep) {
        if rest[1..].starts_with(is_sep) {
            return Err(PathError::Unc);
        }
        parts.clear();
    } else if rest.as_bytes().get(1) == Some(&b':') && rest.as_bytes()[0].is_ascii_alphabetic() {
        if !rest.as_bytes()[0].eq_ignore_ascii_case(&b'c') {
            return Err(PathError::OtherDrive);
        }
        rest = &rest[2..];
        if !rest.is_empty() && !rest.starts_with(is_sep) {
            return Err(PathError::InvalidName);
        }
        parts.clear();
    }

    for part in rest.split(is_sep) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop().ok_or(PathError::Outside)?;
            }
            name => {
                check_name(name)?;
                parts.push(name.to_owned());
            }
        }
    }

    let mut real = files_root.to_path_buf();
    reject_link(&real)?;
    let mut exists = true;
    for part in &parts {
        real.push(part);
        exists = exists && reject_link(&real)?;
    }
    Ok(Resolved {
        virt: VPath(parts),
        real,
    })
}

fn check_name(name: &str) -> Result<(), PathError> {
    if name.contains(':') {
        return Err(PathError::Stream);
    }
    if is_device(name) {
        return Err(PathError::Device);
    }
    let bad = |c: char| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*');
    if name.contains(bad) || name.ends_with(['.', ' ']) {
        return Err(PathError::InvalidName);
    }
    Ok(())
}

/// Windows reserves these names in every folder, with any extension.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    if matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    port.is_some_and(|n| {
        let mut chars = n.chars();
        matches!(chars.next(), Some('0'..='9' | '¹' | '²' | '³')) && chars.next().is_none()
    })
}

/// Returns whether `path` exists. Any reparse point (symlink, junction, mount point) is an error.
fn reject_link(path: &Path) -> Result<bool, PathError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_reparse_point(&meta) => Err(PathError::Link),
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(PathError::Io(e.kind())),
    }
}

pub fn is_reparse_point(meta: &fs::Metadata) -> bool {
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn root() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn at(parts: &[&str]) -> VPath {
        VPath(parts.iter().map(|s| s.to_string()).collect())
    }

    /// Resolves from `C:\docs\work` and returns the path the user would see.
    fn shown(input: &str) -> Result<String, PathError> {
        let r = root();
        resolve(r.path(), &at(&["docs", "work"]), input).map(|x| x.virt.to_string())
    }

    #[test]
    fn relative_and_absolute_paths_resolve_inside_the_root() {
        for (input, want) in [
            ("a.txt", r"C:\docs\work\a.txt"),
            (r"x\y", r"C:\docs\work\x\y"),
            ("x/y", r"C:\docs\work\x\y"),
            (r".\x\.\y\", r"C:\docs\work\x\y"),
            ("", r"C:\docs\work"),
            (".", r"C:\docs\work"),
            ("..", r"C:\docs"),
            (r"..\..", r"C:\"),
            (r"..\other", r"C:\docs\other"),
            (r"\", r"C:\"),
            (r"\top", r"C:\top"),
            ("C:", r"C:\"),
            (r"c:\top\z", r"C:\top\z"),
            ("C:/top", r"C:\top"),
            ("name with spaces.txt", r"C:\docs\work\name with spaces.txt"),
            ("ñandú 日本.txt", r"C:\docs\work\ñandú 日本.txt"),
            (".gitignore", r"C:\docs\work\.gitignore"),
        ] {
            assert_eq!(shown(input).as_deref(), Ok(want), "input {input:?}");
        }
    }

    #[test]
    fn real_path_is_the_root_plus_the_visible_components() {
        let r = root();
        let got = resolve(r.path(), &at(&["docs"]), r"..\a\b.txt").unwrap();
        assert_eq!(got.real, r.path().join("a").join("b.txt"));
    }

    #[test]
    fn parent_components_cannot_leave_the_root() {
        for input in [
            r"..\..\..",
            r"\..",
            r"C:\..",
            r"C:\a\..\..",
            r"..\..\..\files\a",
            "../../../x",
        ] {
            assert_eq!(shown(input), Err(PathError::Outside), "input {input:?}");
        }
    }

    #[test]
    fn unc_and_namespace_paths_are_rejected() {
        for input in [
            r"\\server\share",
            "//server/share",
            r"\/server\share",
            r"\\?\C:\Windows",
            r"\\.\PhysicalDrive0",
            r"\\localhost\c$",
        ] {
            assert_eq!(shown(input), Err(PathError::Unc), "input {input:?}");
        }
    }

    #[test]
    fn other_drives_are_rejected() {
        for input in ["D:", r"D:\x", "z:/x", "d:x"] {
            assert_eq!(shown(input), Err(PathError::OtherDrive), "input {input:?}");
        }
    }

    #[test]
    fn device_names_are_rejected_in_any_position_case_or_extension() {
        for input in [
            "nul",
            "NUL",
            "con.txt",
            r"a\AuX\b",
            "prn.tar.gz",
            "COM1",
            "com0",
            "lpt9.log",
            "COM¹",
            "LPT³.x",
            "nul .txt",
            "CONIN$",
            "conout$",
        ] {
            assert_eq!(shown(input), Err(PathError::Device), "input {input:?}");
        }
        for input in ["console", "com", "com10", "null.txt", "auxiliary"] {
            assert!(shown(input).is_ok(), "input {input:?}");
        }
    }

    #[test]
    fn alternate_data_streams_are_rejected() {
        for input in [
            "a.txt:secret",
            "a.txt::$DATA",
            r"C:\a.txt:s",
            r"dir:x\file",
            r"C:\C:\x",
        ] {
            assert_eq!(shown(input), Err(PathError::Stream), "input {input:?}");
        }
    }

    #[test]
    fn names_windows_would_rewrite_or_refuse_are_rejected() {
        for input in [
            "trailing.",
            "trailing ",
            "...",
            r"a \b",
            "a*",
            "a?",
            "a<b",
            "a>b",
            "a|b",
            "a\"b",
            "a\0b",
            "a\nb",
            "C:relative",
        ] {
            assert_eq!(shown(input), Err(PathError::InvalidName), "input {input:?}");
        }
    }

    #[test]
    fn a_rejected_name_is_not_hidden_by_a_following_parent_component() {
        assert_eq!(shown(r"nul\..\ok"), Err(PathError::Device));
    }

    #[test]
    fn junctions_are_rejected_as_target_and_as_ancestor() {
        let r = root();
        let outside = root();
        fs::write(outside.path().join("secret.txt"), "x").unwrap();
        junction::create(outside.path(), r.path().join("jump")).unwrap();
        for input in ["jump", r"jump\secret.txt", r"jump\not-there"] {
            assert_eq!(
                resolve(r.path(), &VPath::default(), input),
                Err(PathError::Link),
                "input {input:?}"
            );
        }
    }

    #[test]
    fn dangling_junctions_are_rejected() {
        let r = root();
        let outside = root();
        junction::create(outside.path(), r.path().join("jump")).unwrap();
        outside.close().unwrap();
        assert_eq!(
            resolve(r.path(), &VPath::default(), r"jump\x"),
            Err(PathError::Link)
        );
    }

    #[test]
    fn a_root_that_became_a_junction_is_rejected() {
        let r = root();
        let outside = root();
        let link = r.path().join("files");
        junction::create(outside.path(), &link).unwrap();
        assert_eq!(resolve(&link, &VPath::default(), "a"), Err(PathError::Link));
    }

    #[test]
    fn symlinks_are_rejected() {
        let r = root();
        let outside = root();
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "x").unwrap();
        if !crate::session::tests::symlink_file(&secret, &r.path().join("f")) {
            return;
        }
        std::os::windows::fs::symlink_dir(outside.path(), r.path().join("d")).unwrap();
        for input in ["f", "d", r"d\secret.txt"] {
            assert_eq!(
                resolve(r.path(), &VPath::default(), input),
                Err(PathError::Link),
                "input {input:?}"
            );
        }
    }
}
