//! File operations shared by the terminal and the explorer. Every function resolves its paths itself.

use crate::links;
use crate::session::with_retries;
use crate::text;
use crate::vpath::{self, PathError, VPath, is_reparse_point};
use std::io::{Read, Write};
use std::os::windows::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;
use std::{fs, io};

#[derive(Debug)]
pub enum FsError {
    Path(PathError),
    Root,
    NotFound,
    NotEmpty,
    IsFolder,
    NotFolder,
    Exists,
    IntoItself,
    GitInternal,
    Binary,
    Cancelled,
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
            io::ErrorKind::AlreadyExists => FsError::Exists,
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
    let mut delete = || {
        with_retries(|| {
            delete_once(root, path, what).or_else(|e| match e {
                FsError::Io(e) => Err(e),
                other => {
                    refused = Some(other);
                    Ok(())
                }
            })
        })
    };
    if let Err(failed) = delete() {
        // Only inside the chosen folder: a link that cannot be listed may be what stopped it.
        if what != Delete::Any || links::remove(root, path.parts()).unwrap_or(0) == 0 {
            return Err(failed.into());
        }
        delete()?;
    }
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

/// One row of a folder listing. Links are listed as links and never followed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

pub fn list(root: &Path, dir: &VPath) -> Result<Vec<Entry>, FsError> {
    let real = vpath::resolve(root, dir)?;
    if !fs::symlink_metadata(&real)?.is_dir() {
        return Err(FsError::NotFolder);
    }
    let mut entries = Vec::new();
    for item in fs::read_dir(real)? {
        let item = item?;
        // On Windows this comes with the listing itself, without opening the file.
        let Ok(meta) = item.metadata() else { continue };
        let is_link = is_reparse_point(&meta);
        let is_dir = meta.is_dir() && !is_link;
        entries.push(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            is_dir,
            is_link,
            size: if is_dir || is_link { 0 } else { meta.len() },
            modified: meta.modified().ok(),
        });
    }
    Ok(entries)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Size,
    Date,
}

/// Folders first. Ties are broken by name, so that the order is always the same.
pub fn sort(entries: &mut [Entry], by: SortBy, descending: bool) {
    entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    match by {
        SortBy::Name => {}
        SortBy::Size => entries.sort_by_key(|e| (!e.is_dir, e.size)),
        SortBy::Date => entries.sort_by_key(|e| (!e.is_dir, e.modified)),
    }
    if descending {
        let folders = entries.partition_point(|e| e.is_dir);
        entries[..folders].reverse();
        entries[folders..].reverse();
    }
}

/// The real path of something about to be written.
///
/// `.git` is off limits: its configuration can make Git run programs, so only Git may write there.
fn writable(root: &Path, path: &VPath) -> Result<PathBuf, FsError> {
    let internal = |part: &String| {
        let part = part.to_ascii_lowercase();
        part == ".git" || part.starts_with("git~")
    };
    if path.parts().iter().any(internal) {
        return Err(FsError::GitInternal);
    }
    Ok(vpath::resolve(root, path)?)
}

/// Checks that something new may be created at `path`.
pub fn check_new(root: &Path, path: &VPath) -> Result<(), FsError> {
    if exists(&writable(root, path)?) {
        return Err(FsError::Exists);
    }
    Ok(())
}

fn exists(real: &Path) -> bool {
    fs::symlink_metadata(real).is_ok()
}

pub fn is_folder(root: &Path, path: &VPath) -> bool {
    vpath::resolve(root, path).is_ok_and(|real| real.is_dir())
}

pub fn is_file(root: &Path, path: &VPath) -> bool {
    vpath::resolve(root, path).is_ok_and(|real| real.is_file())
}

/// Creates a folder and any missing parents.
pub fn create_folder(root: &Path, path: &VPath) -> Result<(), FsError> {
    let real = writable(root, path)?;
    if exists(&real) {
        return Err(FsError::Exists);
    }
    Ok(fs::create_dir_all(real)?)
}

pub fn write(root: &Path, path: &VPath, text: &str, append: bool) -> Result<(), FsError> {
    let real = writable(root, path)?;
    if real.is_dir() {
        return Err(FsError::IsFolder);
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(append);
    if !append {
        options.write(true).truncate(true);
    }
    Ok(options.open(real)?.write_all(text.as_bytes())?)
}

/// Opens a file for reading.
pub fn open(root: &Path, path: &VPath) -> Result<fs::File, FsError> {
    let real = vpath::resolve(root, path)?;
    if fs::symlink_metadata(&real)?.is_dir() {
        return Err(FsError::IsFolder);
    }
    Ok(fs::File::open(real)?)
}

/// Creates a file that must not exist yet, and opens it for writing.
pub fn create_file(root: &Path, path: &VPath) -> Result<fs::File, FsError> {
    let real = writable(root, path)?;
    if exists(&real) {
        return Err(FsError::Exists);
    }
    Ok(fs::File::create_new(real)?)
}

/// Creates an empty file, or gives an existing one the current date.
pub fn touch(root: &Path, path: &VPath) -> Result<(), FsError> {
    match create_file(root, path) {
        Err(FsError::Exists) => {
            let real = writable(root, path)?;
            if real.is_dir() {
                return Err(FsError::IsFolder);
            }
            let file = fs::OpenOptions::new().write(true).open(real)?;
            Ok(file.set_modified(SystemTime::now())?)
        }
        created => created.map(drop),
    }
}

/// The Windows attributes of an item. A link is not followed.
pub fn attributes(root: &Path, path: &VPath) -> Result<u32, FsError> {
    let real = vpath::resolve_entry(root, path)?;
    Ok(fs::symlink_metadata(real)?.file_attributes())
}

/// Visits everything below a folder, each folder before its contents. Links are visited, not followed.
/// `each` decides whether to go into a folder.
pub fn walk<E: From<FsError>>(
    root: &Path,
    folder: &VPath,
    cancel: &AtomicBool,
    each: &mut dyn FnMut(&VPath, &Entry) -> Result<bool, E>,
) -> Result<(), E> {
    let mut pending = vec![folder.clone()];
    while let Some(folder) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(FsError::Cancelled.into());
        }
        let mut entries = list(root, &folder)?;
        sort(&mut entries, SortBy::Name, false);
        let mut folders = Vec::new();
        for entry in &entries {
            // Names that PoofPC cannot handle, such as those of other programs, are left alone.
            let Ok(path) = folder.child(&entry.name) else {
                continue;
            };
            if each(&path, entry)? && entry.is_dir {
                folders.push(path);
            }
        }
        pending.extend(folders.into_iter().rev());
    }
    Ok(())
}

pub fn has_wildcard(input: &str) -> bool {
    input.contains(['*', '?'])
}

/// The items that fit a path whose last part has `*` or `?`, sorted. Links are left out: they have to
/// be named.
pub fn expand(root: &Path, cwd: &VPath, input: &str) -> Result<Vec<(VPath, Entry)>, FsError> {
    let split = input.rfind(['\\', '/']).map_or(0, |i| i + 1);
    let (folder, pattern) = input.split_at(split);
    let folder = cwd.join(folder)?;
    let mut entries = list(root, &folder)?;
    entries.retain(|e| !e.is_link && text::fits(pattern, &e.name));
    sort(&mut entries, SortBy::Name, false);
    let item = |e: Entry| Some((folder.child(&e.name).ok()?, e));
    Ok(entries.into_iter().filter_map(item).collect())
}

/// Reads at most `limit` bytes. The flag tells whether the file is longer than that.
pub fn read_text(root: &Path, path: &VPath, limit: u64) -> Result<(String, bool), FsError> {
    let real = vpath::resolve(root, path)?;
    if fs::symlink_metadata(&real)?.is_dir() {
        return Err(FsError::IsFolder);
    }
    let mut bytes = Vec::new();
    fs::File::open(real)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Err(FsError::Binary);
    }
    let longer = bytes.len() as u64 > limit;
    bytes.truncate(limit as usize);
    Ok((String::from_utf8_lossy(&bytes).into_owned(), longer))
}

/// Copies a file or a whole folder to a path that must not exist yet.
pub fn copy(root: &Path, from: &VPath, to: &VPath, cancel: &AtomicBool) -> Result<(), FsError> {
    let (source, target) = transfer(root, from, to)?;
    if exists(&target) {
        return Err(FsError::Exists);
    }
    let result = copy_tree(&source, &target, cancel);
    if result.is_err() && exists(&target) {
        // The target did not exist before, so everything in it is our own partial copy.
        let _ = delete(root, to, Delete::Any);
    }
    result
}

fn copy_tree(source: &Path, target: &Path, cancel: &AtomicBool) -> Result<(), FsError> {
    let mut pending = vec![(source.to_path_buf(), target.to_path_buf())];
    while let Some((from, to)) = pending.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(FsError::Cancelled);
        }
        let meta = fs::symlink_metadata(&from)?;
        if is_reparse_point(&meta) {
            return Err(PathError::Link.into());
        }
        if meta.is_dir() {
            fs::create_dir(&to)?;
            for item in fs::read_dir(&from)? {
                let item = item?;
                pending.push((item.path(), to.join(item.file_name())));
            }
        } else {
            fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Moves or renames to a path that must not exist yet. Changing only the case is fine.
pub fn rename(root: &Path, from: &VPath, to: &VPath) -> Result<(), FsError> {
    let (source, target) = transfer(root, from, to)?;
    if exists(&target) && !from.same_as(to) {
        return Err(FsError::Exists);
    }
    Ok(fs::rename(source, target)?)
}

/// The checks shared by `copy` and `rename`.
fn transfer(root: &Path, from: &VPath, to: &VPath) -> Result<(PathBuf, PathBuf), FsError> {
    if from.is_root() {
        return Err(FsError::Root);
    }
    let source = vpath::resolve(root, from)?;
    let target = writable(root, to)?;
    fs::symlink_metadata(&source)?;
    if to.is_below(from) {
        return Err(FsError::IntoItself);
    }
    Ok((source, target))
}

/// `name` inside `dir`, numbered as in "name (2).txt" if it is already taken.
pub fn free_name(root: &Path, dir: &VPath, name: &str) -> Result<VPath, FsError> {
    let split = name.rfind('.').filter(|&i| i > 0).unwrap_or(name.len());
    let (stem, extension) = name.split_at(split);
    let mut candidate = dir.child(name)?;
    let mut n = 2;
    while exists(&vpath::resolve_entry(root, &candidate)?) {
        candidate = dir.child(&format!("{stem} ({n}){extension}"))?;
        n += 1;
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::tests::{BETWEEN_ATTEMPTS, rename_between_attempts, symlink_file};
    use std::fs;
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
    fn wildcards_only_match_in_the_last_part_and_skip_links() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\sub.txt")).unwrap();
        for name in ["a.txt", "B.TXT", "c.md", r"a\d.txt"] {
            fs::write(f.root.join(name), "").unwrap();
        }
        junction::create(&f.outside, f.root.join("jump.txt")).unwrap();
        let expand = |input: &str| {
            let found = expand(&f.root, &VPath::default(), input)?;
            let names: Vec<_> = found.iter().map(|(p, _)| p.to_string()).collect();
            Ok::<_, FsError>(names.join(" "))
        };
        assert_eq!(expand("*.txt").unwrap(), r"C:\a.txt C:\B.TXT");
        assert_eq!(expand(r"a\*").unwrap(), r"C:\a\sub.txt C:\a\d.txt");
        assert_eq!(expand("?.md").unwrap(), r"C:\c.md");
        assert_eq!(expand("*.zip").unwrap(), "");
        for input in [
            r"..\*",
            r"*\x*",
            r"jump.txt\*",
            r"D:\*",
            r"\\server\share\*",
            r"C:\..\*",
        ] {
            assert!(expand(input).is_err(), "{input}");
        }
    }

    #[test]
    fn touch_creates_or_updates_but_never_changes_content() {
        let f = fixture();
        touch(&f.root, &v("new.txt")).unwrap();
        assert_eq!(fs::read(f.root.join("new.txt")).unwrap(), b"");
        let old = f.root.join("old.txt");
        fs::write(&old, "content").unwrap();
        let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let file = fs::File::options().write(true).open(&old).unwrap();
        file.set_modified(long_ago).unwrap();
        drop(file);
        touch(&f.root, &v("old.txt")).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"content");
        assert!(fs::metadata(&old).unwrap().modified().unwrap() > long_ago);
        fs::create_dir(f.root.join("dir")).unwrap();
        assert!(matches!(touch(&f.root, &v("dir")), Err(FsError::IsFolder)));
        assert!(matches!(
            touch(&f.root, &v(r".git\config")),
            Err(FsError::GitInternal)
        ));
    }

    #[test]
    fn nothing_new_is_created_or_read_through_a_link() {
        let f = fixture();
        junction::create(&f.outside, f.root.join("jump")).unwrap();
        for path in [r"jump\canary.txt", r"jump\new.txt", "jump"] {
            assert!(create_file(&f.root, &v(path)).is_err(), "{path}");
            assert!(touch(&f.root, &v(path)).is_err(), "{path}");
            assert!(open(&f.root, &v(path)).is_err(), "{path}");
        }
        if symlink_file(&f.outside.join("canary.txt"), &f.root.join("s")) {
            assert!(create_file(&f.root, &v("s")).is_err());
            assert!(touch(&f.root, &v("s")).is_err());
            assert!(open(&f.root, &v("s")).is_err());
        }
        assert_eq!(fs::read_dir(&f.outside).unwrap().count(), 2);
        f.assert_outside_intact();
        assert!(attributes(&f.root, &v(r"jump\canary.txt")).is_err());
        assert_ne!(attributes(&f.root, &v("jump")).unwrap() & 0x400, 0);
    }

    #[test]
    fn walking_shows_links_without_following_them() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\b")).unwrap();
        fs::write(f.root.join(r"a\b\x.txt"), "").unwrap();
        fs::write(f.root.join("z.txt"), "").unwrap();
        junction::create(&f.outside, f.root.join(r"a\jump")).unwrap();
        let mut seen = Vec::new();
        let never = AtomicBool::new(false);
        let mut each = |path: &VPath, _: &Entry| {
            seen.push(path.to_string());
            Ok::<_, FsError>(true)
        };
        walk(&f.root, &VPath::default(), &never, &mut each).unwrap();
        assert_eq!(
            seen,
            [
                r"C:\a",
                r"C:\z.txt",
                r"C:\a\b",
                r"C:\a\jump",
                r"C:\a\b\x.txt"
            ]
        );
        never.store(true, Ordering::Relaxed);
        let stopped = walk(&f.root, &VPath::default(), &never, &mut |_, _| {
            Ok::<_, FsError>(true)
        });
        assert!(matches!(stopped, Err(FsError::Cancelled)));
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

    #[test]
    fn delete_removes_links_that_deny_listing_only_inside_the_chosen_folder() {
        let f = fixture();
        let other = links::tests::Outside::create(f.root.with_file_name("other"));
        for name in ["chosen", "chosen too", "neighbour"] {
            let dir = f.root.join("parent").join(name).join("deep");
            fs::create_dir_all(&dir).unwrap();
            links::tests::closed_link(&other.dir, &dir.join("outside"));
            links::tests::closed_link(&f.root, &dir.join("up"));
        }
        // As the user may type it, in another case.
        delete(&f.root, &v(r"PARENT\Chosen"), Delete::Any).unwrap();
        assert!(!f.root.join(r"parent\chosen").exists());
        for name in ["chosen too", "neighbour"] {
            let dir = f.root.join("parent").join(name).join("deep");
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
        f.assert_outside_intact();
        other.assert_intact();
    }

    #[test]
    fn delete_only_looks_for_links_after_a_failure() {
        let f = fixture();
        fs::create_dir(f.root.join("a")).unwrap();
        junction::create(&f.outside, f.root.join(r"a\jump")).unwrap();
        links::tests::at_each_step(|_| panic!("nothing had failed"));
        delete(&f.root, &v("a"), Delete::Any).unwrap();
        assert!(!f.root.join("a").exists());
        f.assert_outside_intact();
    }

    /// The first attempts fail because of the link. Meanwhile, its folder is replaced by a link to a
    /// folder with the same names outside.
    #[test]
    fn delete_does_not_look_for_links_through_a_replaced_folder() {
        let f = fixture();
        let twin = f.outside.join("sub").join("jump");
        links::tests::closed_link(&f.outside, &twin);
        fs::create_dir_all(f.root.join(r"a\sub")).unwrap();
        links::tests::closed_link(&f.outside, &f.root.join(r"a\sub\jump"));
        std::thread::scope(|scope| {
            let deletion = scope.spawn(|| delete(&f.root, &v(r"a\sub"), Delete::Any));
            std::thread::sleep(BETWEEN_ATTEMPTS);
            rename_between_attempts(&f.root.join("a"), &f.root.join("moved"));
            junction::create(&f.outside, f.root.join("a")).unwrap();
            assert!(deletion.join().unwrap().is_err());
        });
        assert!(links::tests::exists(&twin));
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
        // On a busy PC an attempt can come after the release and before the swap. It then rightly
        // deletes the original, or finds nothing, and the test needs another round.
        let refused = (0..10).any(|_| {
            let f = fixture();
            fs::create_dir(f.root.join("a")).unwrap();
            fs::write(f.root.join(r"a\canary.txt"), "mine").unwrap();
            let busy = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(f.root.join(r"a\canary.txt"))
                .unwrap();
            let result = std::thread::scope(|scope| {
                let deletion = scope.spawn(|| delete(&f.root, &v(r"a\canary.txt"), Delete::File));
                std::thread::sleep(Duration::from_millis(500));
                drop(busy);
                fs::rename(f.root.join("a"), f.root.join("moved")).unwrap();
                junction::create(&f.outside, f.root.join("a")).unwrap();
                deletion.join().unwrap()
            });
            f.assert_outside_intact();
            match result {
                Err(FsError::Path(PathError::Link)) => true,
                Ok(()) => false,
                Err(e) => panic!("{e:?}"),
            }
        });
        assert!(refused, "the swap never came between two attempts");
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

    #[test]
    fn deleting_a_read_only_hard_link_leaves_the_outside_file_read_only() {
        let f = fixture();
        let outside = f.outside.join("canary.txt");
        let mut perm = fs::metadata(&outside).unwrap().permissions();
        perm.set_readonly(true);
        fs::set_permissions(&outside, perm).unwrap();
        fs::create_dir(f.root.join("package")).unwrap();
        for (link, target, what) in [
            ("linked.txt", "linked.txt", Delete::File),
            (r"package\linked.txt", "package", Delete::Any),
        ] {
            fs::hard_link(&outside, f.root.join(link)).unwrap();
            delete(&f.root, &v(target), what).unwrap();
            assert!(!f.root.join(target).exists());
            assert!(fs::metadata(&outside).unwrap().permissions().readonly());
        }
        f.assert_outside_intact();
    }

    static GO: AtomicBool = AtomicBool::new(false);

    #[test]
    fn list_reports_names_kinds_and_sizes() {
        let f = fixture();
        fs::create_dir(f.root.join("dir")).unwrap();
        fs::write(f.root.join("a.txt"), "12345").unwrap();
        junction::create(&f.outside, f.root.join("jump")).unwrap();
        let mut got = list(&f.root, &v("")).unwrap();
        got.sort_by(|a, b| a.name.cmp(&b.name));
        let brief: Vec<_> = got
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir, e.is_link, e.size))
            .collect();
        assert_eq!(
            brief,
            [
                ("a.txt", false, false, 5),
                ("dir", true, false, 0),
                ("jump", false, true, 0)
            ]
        );
        assert!(got[0].modified.is_some());
        assert!(matches!(
            list(&f.root, &v("jump")),
            Err(FsError::Path(PathError::Link))
        ));
        assert!(matches!(
            list(&f.root, &v("a.txt")),
            Err(FsError::NotFolder)
        ));
        assert!(matches!(list(&f.root, &v("nope")), Err(FsError::NotFound)));
    }

    #[test]
    fn create_folder_makes_parents_and_refuses_existing_items() {
        let f = fixture();
        create_folder(&f.root, &v(r"a\b\c")).unwrap();
        assert!(f.root.join(r"a\b\c").is_dir());
        for existing in ["a", ""] {
            assert!(matches!(
                create_folder(&f.root, &v(existing)),
                Err(FsError::Exists)
            ));
        }
    }

    #[test]
    fn write_replaces_or_appends() {
        let f = fixture();
        write(&f.root, &v("a.txt"), "one\n", false).unwrap();
        write(&f.root, &v("a.txt"), "two\n", true).unwrap();
        assert_eq!(
            fs::read_to_string(f.root.join("a.txt")).unwrap(),
            "one\ntwo\n"
        );
        write(&f.root, &v("a.txt"), "new", false).unwrap();
        assert_eq!(fs::read_to_string(f.root.join("a.txt")).unwrap(), "new");
        fs::create_dir(f.root.join("d")).unwrap();
        assert!(matches!(
            write(&f.root, &v("d"), "x", false),
            Err(FsError::IsFolder)
        ));
    }

    #[test]
    fn read_text_is_limited_and_refuses_binary_files() {
        let f = fixture();
        fs::write(f.root.join("a.txt"), "ñandú").unwrap();
        fs::write(f.root.join("big.txt"), "x".repeat(50)).unwrap();
        fs::write(f.root.join("b.bin"), [1, 0, 2]).unwrap();
        assert_eq!(
            read_text(&f.root, &v("a.txt"), 100).unwrap(),
            ("ñandú".into(), false)
        );
        assert_eq!(
            read_text(&f.root, &v("big.txt"), 10).unwrap(),
            ("x".repeat(10), true)
        );
        assert!(!read_text(&f.root, &v("big.txt"), 50).unwrap().1);
        assert!(matches!(
            read_text(&f.root, &v("b.bin"), 10),
            Err(FsError::Binary)
        ));
        assert!(matches!(
            read_text(&f.root, &v(""), 10),
            Err(FsError::IsFolder)
        ));
    }

    #[test]
    fn copy_duplicates_files_and_folders() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\b")).unwrap();
        fs::write(f.root.join(r"a\b\x.txt"), "x").unwrap();
        copy(&f.root, &v("a"), &v("c"), &GO).unwrap();
        copy(&f.root, &v(r"a\b\x.txt"), &v("y.txt"), &GO).unwrap();
        assert_eq!(fs::read_to_string(f.root.join(r"c\b\x.txt")).unwrap(), "x");
        assert!(f.root.join(r"a\b\x.txt").exists() && f.root.join("y.txt").exists());
    }

    #[test]
    fn copy_and_rename_never_overwrite_or_nest_into_themselves() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"a\b")).unwrap();
        fs::write(f.root.join("one.txt"), "1").unwrap();
        fs::write(f.root.join("two.txt"), "2").unwrap();
        for op in [
            (|r: &Path, a: &VPath, b: &VPath| copy(r, a, b, &GO))
                as fn(&Path, &VPath, &VPath) -> Result<(), FsError>,
            rename,
        ] {
            assert!(matches!(
                op(&f.root, &v("one.txt"), &v("two.txt")),
                Err(FsError::Exists)
            ));
            for inside in [r"a\b\new", r"A\new"] {
                assert!(matches!(
                    op(&f.root, &v("a"), &v(inside)),
                    Err(FsError::IntoItself)
                ));
            }
            assert!(matches!(
                op(&f.root, &v(""), &v("x")),
                Err(FsError::Root | FsError::IntoItself)
            ));
            assert!(matches!(
                op(&f.root, &v("missing"), &v("x")),
                Err(FsError::NotFound)
            ));
        }
        assert_eq!(fs::read_to_string(f.root.join("two.txt")).unwrap(), "2");
    }

    #[test]
    fn copy_refuses_links_and_leaves_no_partial_result() {
        let f = fixture();
        fs::create_dir(f.root.join("a")).unwrap();
        fs::write(f.root.join(r"a\1.txt"), "x").unwrap();
        junction::create(&f.outside, f.root.join(r"a\jump")).unwrap();
        assert!(copy(&f.root, &v("a"), &v("c"), &GO).is_err());
        assert!(!f.root.join("c").exists());
        f.assert_outside_intact();
    }

    #[test]
    fn a_cancelled_copy_leaves_no_partial_result() {
        let f = fixture();
        fs::create_dir(f.root.join("a")).unwrap();
        fs::write(f.root.join(r"a\1.txt"), "x").unwrap();
        assert!(matches!(
            copy(&f.root, &v("a"), &v("c"), &AtomicBool::new(true)),
            Err(FsError::Cancelled)
        ));
        assert!(!f.root.join("c").exists());
    }

    #[test]
    fn rename_moves_and_can_change_only_the_case() {
        let f = fixture();
        fs::create_dir(f.root.join("dir")).unwrap();
        fs::write(f.root.join("a.txt"), "x").unwrap();
        rename(&f.root, &v("a.txt"), &v(r"dir\b.txt")).unwrap();
        assert!(!f.root.join("a.txt").exists());
        rename(&f.root, &v("dir"), &v("DIR")).unwrap();
        assert_eq!(list(&f.root, &v("")).unwrap()[0].name, "DIR");
        assert!(f.root.join(r"DIR\b.txt").exists());
    }

    /// Whoever writes `.git\config` can make Git run programs, so only Git itself may do it.
    #[test]
    fn git_internals_cannot_be_written() {
        let f = fixture();
        fs::create_dir_all(f.root.join(r"repo\.git")).unwrap();
        fs::write(f.root.join("evil"), "x").unwrap();
        for path in [r"repo\.git\config", r"repo\.GIT\x", r"repo\GIT~1\x", ".git"] {
            let p = v(path);
            assert!(matches!(
                write(&f.root, &p, "x", true),
                Err(FsError::GitInternal)
            ));
            assert!(matches!(
                create_folder(&f.root, &p),
                Err(FsError::GitInternal)
            ));
            assert!(matches!(
                copy(&f.root, &v("evil"), &p, &GO),
                Err(FsError::GitInternal)
            ));
            assert!(matches!(
                rename(&f.root, &v("evil"), &p),
                Err(FsError::GitInternal)
            ));
        }
        write(&f.root, &v(r"repo\.gitignore"), "x", false).unwrap();
        copy(&f.root, &v("repo"), &v("repo2"), &GO).unwrap();
        delete(&f.root, &v("repo"), Delete::Any).unwrap();
    }

    #[test]
    fn sort_keeps_folders_first_in_both_directions() {
        let entry = |name: &str, is_dir, size| Entry {
            name: name.into(),
            is_dir,
            is_link: false,
            size,
            modified: None,
        };
        let mut e = vec![
            entry("b.txt", false, 1),
            entry("Z", true, 0),
            entry("A.txt", false, 9),
            entry("c.txt", false, 1),
            entry("y", true, 0),
        ];
        let mut order = |by, descending| {
            sort(&mut e, by, descending);
            let names: Vec<_> = e.iter().map(|e| e.name.clone()).collect();
            names.join(" ")
        };
        assert_eq!(order(SortBy::Name, false), "y Z A.txt b.txt c.txt");
        assert_eq!(order(SortBy::Name, true), "Z y c.txt b.txt A.txt");
        assert_eq!(order(SortBy::Size, false), "y Z b.txt c.txt A.txt");
        assert_eq!(order(SortBy::Size, true), "Z y A.txt c.txt b.txt");
    }

    #[test]
    fn free_name_numbers_duplicates_before_the_extension() {
        let f = fixture();
        let name = |n| free_name(&f.root, &v(""), n).unwrap().to_string();
        assert_eq!(name("a.txt"), r"C:\a.txt");
        fs::write(f.root.join("a.txt"), "").unwrap();
        fs::write(f.root.join("a (2).txt"), "").unwrap();
        fs::write(f.root.join(".env"), "").unwrap();
        assert_eq!(name("a.txt"), r"C:\a (3).txt");
        assert_eq!(name(".env"), r"C:\.env (2)");
    }
}
