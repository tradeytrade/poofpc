//! File operations shared by the terminal and the explorer. Every function resolves its paths itself.

use crate::session::with_retries;
use crate::vpath::{self, PathError, VPath, is_reparse_point};
use std::os::windows::fs::FileTypeExt;
use std::path::Path;
use std::{fs, io};

#[derive(Debug)]
pub enum FsError {
    Path(PathError),
    Root,
    NotFound,
    NotEmpty,
    IsFolder,
    NotFolder,
    Io(io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Delete {
    File,
    EmptyFolder,
    Any,
}

impl From<PathError> for FsError {
    fn from(e: PathError) -> Self {
        FsError::Path(e)
    }
}

impl From<io::Error> for FsError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound => FsError::NotFound,
            io::ErrorKind::DirectoryNotEmpty => FsError::NotEmpty,
            _ => FsError::Io(e),
        }
    }
}

/// Deletes an item inside `root`, never `root` itself. A link is removed without touching its target.
pub fn delete(root: &Path, path: &VPath, what: Delete) -> Result<(), FsError> {
    if path.is_root() {
        return Err(FsError::Root);
    }
    fs::symlink_metadata(vpath::resolve_entry(root, path)?)?;
    // Everything is checked again on every attempt, because the disk may change between them.
    let mut refused = None;
    with_retries(|| {
        delete_once(root, path, what).or_else(|e| match e {
            FsError::Io(e) => Err(e),
            other => {
                refused = Some(other);
                Ok(())
            }
        })
    })?;
    match refused {
        None | Some(FsError::NotFound) => Ok(()),
        Some(e) => Err(e),
    }
}

fn delete_once(root: &Path, path: &VPath, what: Delete) -> Result<(), FsError> {
    let real = vpath::resolve_entry(root, path)?;
    let meta = fs::symlink_metadata(&real)?;
    if is_reparse_point(&meta) {
        if meta.is_dir() || meta.file_type().is_symlink_dir() {
            fs::remove_dir(&real)?;
        } else {
            fs::remove_file(&real)?;
        }
        return Ok(());
    }
    match (what, meta.is_dir()) {
        (Delete::File, true) => return Err(FsError::IsFolder),
        (Delete::EmptyFolder, false) => return Err(FsError::NotFolder),
        (_, false) => fs::remove_file(&real)?,
        (Delete::EmptyFolder, true) => fs::remove_dir(&real)?,
        // Not `?`: a busy folder can look "not empty" for a moment, which is worth a retry.
        (Delete::Any, true) => fs::remove_dir_all(&real).map_err(FsError::Io)?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::symlink_file;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    struct Fixture {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        outside: PathBuf,
    }

    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let (root, outside) = (base.join("files"), base.join("outside"));
        fs::create_dir(&root).unwrap();
        fs::create_dir_all(outside.join("sub")).unwrap();
        fs::write(outside.join("canary.txt"), "alive").unwrap();
        fs::write(outside.join("sub").join("canary.txt"), "alive").unwrap();
        Fixture {
            _tmp: tmp,
            root,
            outside,
        }
    }

    impl Fixture {
        fn assert_outside_intact(&self) {
            for p in ["canary.txt", r"sub\canary.txt"] {
                assert_eq!(fs::read_to_string(self.outside.join(p)).unwrap(), "alive");
            }
        }
    }

    fn v(path: &str) -> VPath {
        VPath::default().join(path).unwrap()
    }

    const ALL: [Delete; 3] = [Delete::File, Delete::EmptyFolder, Delete::Any];

    #[test]
    fn delete_never_removes_the_root_itself() {
        let f = fixture();
        for input in ["", ".", r"\", r"C:\", "C:", r"a\..", r"C:\a\.."] {
            for what in ALL {
                assert!(
                    matches!(delete(&f.root, &v(input), what), Err(FsError::Root)),
                    "{input:?} {what:?}"
                );
            }
        }
        assert!(f.root.is_dir());
    }

    #[test]
    fn delete_any_removes_files_and_whole_folders_but_not_siblings() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\b\c")).unwrap();
        fs::write(f.root.join(r"a\b\c\x.txt"), "x").unwrap();
        fs::write(f.root.join(r"a\one.txt"), "x").unwrap();
        fs::write(f.root.join("keep.txt"), "x").unwrap();
        delete(&f.root, &v(r"a\one.txt"), Delete::Any).unwrap();
        assert!(!f.root.join(r"a\one.txt").exists());
        assert!(f.root.join(r"a\b\c\x.txt").exists());
        delete(&f.root, &v("a"), Delete::Any).unwrap();
        assert!(!f.root.join("a").exists());
        assert!(f.root.join("keep.txt").exists());
    }

    #[test]
    fn delete_file_refuses_folders_and_delete_empty_folder_refuses_the_rest() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"full\sub")).unwrap();
        fs::write(f.root.join("a.txt"), "x").unwrap();
        let start = Instant::now();
        assert!(matches!(
            delete(&f.root, &v("full"), Delete::File),
            Err(FsError::IsFolder)
        ));
        assert!(matches!(
            delete(&f.root, &v("full"), Delete::EmptyFolder),
            Err(FsError::NotEmpty)
        ));
        assert!(matches!(
            delete(&f.root, &v("a.txt"), Delete::EmptyFolder),
            Err(FsError::NotFolder)
        ));
        for what in ALL {
            assert!(matches!(
                delete(&f.root, &v("missing"), what),
                Err(FsError::NotFound)
            ));
        }
        assert!(start.elapsed() < Duration::from_millis(500), "no retries");
        assert!(f.root.join(r"full\sub").exists() && f.root.join("a.txt").exists());
        delete(&f.root, &v(r"full\sub"), Delete::EmptyFolder).unwrap();
        delete(&f.root, &v("a.txt"), Delete::File).unwrap();
        assert!(!f.root.join(r"full\sub").exists() && !f.root.join("a.txt").exists());
    }

    #[test]
    fn deleting_a_junction_removes_the_junction_and_not_its_target() {
        let f = fixture();
        for what in ALL {
            let link = f.root.join("jump");
            junction::create(&f.outside, &link).unwrap();
            delete(&f.root, &v("jump"), what).unwrap();
            assert!(fs::symlink_metadata(&link).is_err(), "{what:?}");
            f.assert_outside_intact();
        }
    }

    #[test]
    fn deleting_a_symlink_removes_the_symlink_and_not_its_target() {
        let f = fixture();
        for what in ALL {
            let (file, dir) = (f.root.join("f"), f.root.join("d"));
            if !symlink_file(&f.outside.join("canary.txt"), &file) {
                return;
            }
            std::os::windows::fs::symlink_dir(&f.outside, &dir).unwrap();
            delete(&f.root, &v("f"), what).unwrap();
            delete(&f.root, &v("d"), what).unwrap();
            assert!(fs::symlink_metadata(&file).is_err(), "{what:?}");
            assert!(fs::symlink_metadata(&dir).is_err(), "{what:?}");
            f.assert_outside_intact();
        }
    }

    #[test]
    fn deleting_a_dangling_link_works() {
        let f = fixture();
        junction::create(f.outside.join("sub"), f.root.join("jump")).unwrap();
        fs::remove_dir_all(f.outside.join("sub")).unwrap();
        delete(&f.root, &v("jump"), Delete::Any).unwrap();
        assert!(fs::symlink_metadata(f.root.join("jump")).is_err());
    }

    #[test]
    fn deleting_a_folder_that_contains_links_leaves_their_targets() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\b")).unwrap();
        junction::create(&f.outside, f.root.join(r"a\b\jump")).unwrap();
        delete(&f.root, &v("a"), Delete::Any).unwrap();
        assert!(!f.root.join("a").exists());
        f.assert_outside_intact();
    }

    #[test]
    fn nothing_is_deleted_through_a_link() {
        let f = fixture();
        junction::create(&f.outside, f.root.join("jump")).unwrap();
        for path in [r"jump\canary.txt", r"jump\sub", r"jump\sub\canary.txt"] {
            for what in ALL {
                assert!(matches!(
                    delete(&f.root, &v(path), what),
                    Err(FsError::Path(PathError::Link))
                ));
            }
        }
        f.assert_outside_intact();
    }

    /// The path was fine when the user chose it; its folder becomes a junction before the deletion.
    #[test]
    fn the_path_is_checked_again_when_deleting() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\sub")).unwrap();
        fs::write(f.root.join(r"a\canary.txt"), "mine").unwrap();
        let chosen = [v(r"a\canary.txt"), v(r"a\sub")];
        for path in &chosen {
            assert!(crate::vpath::resolve(&f.root, path).is_ok());
        }
        fs::remove_dir_all(f.root.join("a")).unwrap();
        junction::create(&f.outside, f.root.join("a")).unwrap();
        for path in &chosen {
            assert!(matches!(
                delete(&f.root, path, Delete::Any),
                Err(FsError::Path(PathError::Link))
            ));
        }
        f.assert_outside_intact();
    }

    /// The swap happens while a locked file keeps the deletion retrying.
    #[test]
    fn the_path_is_checked_again_on_every_retry() {
        use std::os::windows::fs::OpenOptionsExt;
        let f = fixture();
        fs::create_dir(f.root.join("a")).unwrap();
        fs::write(f.root.join(r"a\canary.txt"), "mine").unwrap();
        let busy = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(f.root.join(r"a\canary.txt"))
            .unwrap();
        std::thread::scope(|scope| {
            let deletion = scope.spawn(|| delete(&f.root, &v(r"a\canary.txt"), Delete::File));
            std::thread::sleep(Duration::from_millis(500));
            drop(busy);
            fs::rename(f.root.join("a"), f.root.join("moved")).unwrap();
            junction::create(&f.outside, f.root.join("a")).unwrap();
            assert!(matches!(
                deletion.join().unwrap(),
                Err(FsError::Path(PathError::Link))
            ));
        });
        f.assert_outside_intact();
    }

    #[test]
    fn a_root_replaced_by_a_link_blocks_every_deletion() {
        let f = fixture();
        fs::remove_dir(&f.root).unwrap();
        junction::create(&f.outside, &f.root).unwrap();
        for what in ALL {
            assert!(matches!(
                delete(&f.root, &v("canary.txt"), what),
                Err(FsError::Path(PathError::Link))
            ));
        }
        f.assert_outside_intact();
    }

    #[test]
    fn delete_removes_read_only_files() {
        let f = fixture();
        let p = f.root.join("ro.txt");
        fs::write(&p, "x").unwrap();
        let mut perm = fs::metadata(&p).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&p, perm).unwrap();
        delete(&f.root, &v("ro.txt"), Delete::File).unwrap();
        assert!(!p.exists());
    }
}
