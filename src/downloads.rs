//! Where the browser may save files: always `C:\Downloads`, under a safe name.

use crate::fsops::{self, FsError};
use crate::vpath::{self, VPath};
use std::path::{Path, PathBuf};

const FOLDER: &str = "Downloads";
/// Keeps the whole real path short enough for WebView2, which has no support for long paths.
const LONGEST_NAME: usize = 100;

/// A file name from whatever a website proposes, without folders or misleading characters.
pub fn safe_name(proposed: &str) -> String {
    let last = proposed.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = last
        .chars()
        // These reverse text, so that `cod.exe` can look like `exe.doc`.
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .map(|c| if c.is_control() || r#"<>:"|?*"#.contains(c) { '_' } else { c })
        .collect();
    let name = name.trim().trim_end_matches(['.', ' ']);
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 20 => name.split_at(dot),
        _ => (name, ""),
    };
    let room = LONGEST_NAME - extension.chars().count();
    let stem: String = stem.chars().take(room).collect();
    let name = format!("{}{extension}", stem.trim_end());
    if name.is_empty() {
        "download".to_owned()
    } else if VPath::default().child(&name).is_err() {
        // A name that Windows reserves, such as `con.txt`.
        format!("_{name}")
    } else {
        name
    }
}

/// Finds a file in `C:\Downloads` that does not exist and that no other download is `taking`.
pub fn choose(root: &Path, proposed: &str, taking: &[VPath]) -> Result<(VPath, PathBuf), FsError> {
    let folder = VPath::default().child(FOLDER)?;
    if !fsops::is_folder(root, &folder) {
        fsops::create_folder(root, &folder)?;
    }
    let name = safe_name(proposed);
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name.as_str(), ""),
    };
    for n in 1..1000 {
        let path = match n {
            1 => folder.child(&name)?,
            _ => folder.child(&format!("{stem} ({n}){extension}"))?,
        };
        if taking.iter().any(|t| t.same_as(&path)) {
            continue;
        }
        match fsops::check_new(root, &path) {
            Ok(()) => return Ok((path.clone(), vpath::resolve(root, &path)?)),
            Err(FsError::Exists) => {}
            Err(e) => return Err(e),
        }
    }
    Err(FsError::Exists)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn names_from_websites_become_safe() {
        for (proposed, safe) in [
            ("report.pdf", "report.pdf"),
            ("canción ñandú 日本.txt", "canción ñandú 日本.txt"),
            (r"C:\Users\me\Downloads\a.zip", "a.zip"),
            (r"..\..\evil.exe", "evil.exe"),
            ("../../evil.exe", "evil.exe"),
            ("a.txt:hidden", "a.txt_hidden"),
            ("what?*<>|\"\n.txt", "what_______.txt"),
            ("invoice\u{202e}fdp.exe", "invoicefdp.exe"),
            ("name. . ", "name"),
            ("CON", "_CON"),
            ("nul.txt", "_nul.txt"),
            ("com1.tar.gz", "_com1.tar.gz"),
            ("", "download"),
            ("..", "download"),
            ("/", "download"),
            (" .. ", "download"),
            (".gitignore", ".gitignore"),
        ] {
            assert_eq!(safe_name(proposed), safe, "{proposed:?}");
        }
        let long = safe_name(&format!("{}.tar.gz", "ñ".repeat(300)));
        assert!(long.chars().count() <= LONGEST_NAME && long.ends_with(".gz"));
        let no_extension = safe_name(&format!("a.{}", "x".repeat(300)));
        assert_eq!(no_extension.chars().count(), LONGEST_NAME);
    }

    fn root() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap().join("files");
        fs::create_dir(&root).unwrap();
        (tmp, root)
    }

    #[test]
    fn existing_files_and_running_downloads_are_never_overwritten() {
        let (_tmp, root) = root();
        let (first, real) = choose(&root, "a.txt", &[]).unwrap();
        assert_eq!(first.to_string(), r"C:\Downloads\a.txt");
        assert_eq!(real, root.join("Downloads").join("a.txt"));
        let (second, _) = choose(&root, "A.TXT", std::slice::from_ref(&first)).unwrap();
        assert_eq!(second.to_string(), r"C:\Downloads\A (2).TXT");
        fs::write(&real, "mine").unwrap();
        fs::create_dir(root.join("Downloads").join("a (2).txt")).unwrap();
        let (third, _) = choose(&root, "a.txt", &[]).unwrap();
        assert_eq!(third.to_string(), r"C:\Downloads\a (3).txt");
        assert_eq!(fs::read_to_string(real).unwrap(), "mine");
    }

    #[test]
    fn a_downloads_folder_that_is_a_link_or_a_file_is_refused() {
        let (tmp, root) = root();
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        junction::create(&outside, root.join("Downloads")).unwrap();
        assert!(choose(&root, "a.txt", &[]).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        fs::remove_dir(root.join("Downloads")).unwrap();
        fs::write(root.join("Downloads"), "x").unwrap();
        assert!(choose(&root, "a.txt", &[]).is_err());
    }
}
