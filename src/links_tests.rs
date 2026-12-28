use super::*;
use std::cell::RefCell;
use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Command;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;

type Hook = Box<dyn FnMut(Step)>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

pub(super) fn step(step: Step) {
    HOOK.with_borrow_mut(|hook| {
        if let Some(hook) = hook {
            hook(step);
        }
    });
}

/// Runs `action` at every step of the cleanups in this thread.
pub fn at_each_step(action: impl FnMut(Step) + 'static) {
    HOOK.set(Some(Box::new(action)));
}

/// Runs `action` the first time that a cleanup in this thread reaches `when`.
fn once_at(when: Step, action: impl FnOnce() + 'static) {
    let mut action = Some(action);
    at_each_step(move |step| {
        if step == when
            && let Some(action) = action.take()
        {
            action();
        }
    });
}

fn icacls(path: &Path, arguments: &[&str]) -> String {
    let path = path.to_str().unwrap().trim_start_matches(r"\\?\");
    let output = Command::new("icacls").arg(path).args(arguments).output();
    let output = output.unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Nobody may list the item any more, as Windows does with `Content.IE5`. `*` works for many.
pub fn deny_listing(path: &Path) {
    icacls(path, &["/deny", "*S-1-1-0:(RD)", "/L", "/Q"]);
}

/// A junction that nobody may list.
pub fn closed_link(target: &Path, link: &Path) {
    junction::create(target, link).unwrap();
    deny_listing(link);
    assert!(fs::read_dir(link).is_err(), "it should deny listing");
}

pub fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// A folder outside the session with contents, attributes, permissions and a link of its own.
pub struct Outside {
    pub dir: PathBuf,
    before: String,
}

impl Outside {
    pub fn create(dir: PathBuf) -> Self {
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::create_dir_all(dir.join("further")).unwrap();
        fs::write(dir.join("further").join("far.txt"), "far").unwrap();
        fs::write(dir.join("own.txt"), "own").unwrap();
        let read_only = dir.join("sub").join("read-only.txt");
        fs::write(&read_only, "keep").unwrap();
        let mut permissions = fs::metadata(&read_only).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&read_only, permissions).unwrap();
        // The same name as links in the tests, so that a cleanup that comes here removes them.
        junction::create(dir.join("further"), dir.join("jump")).unwrap();
        closed_link(&dir.join("further"), &dir.join("sub").join("jump"));
        let before = snapshot(&dir);
        Self { dir, before }
    }

    pub fn assert_intact(&self) {
        assert_eq!(snapshot(&self.dir), self.before);
    }
}

/// Every item with its contents, attributes, date, link target and permissions.
fn snapshot(dir: &Path) -> String {
    fn walk(dir: &Path, all: &mut Vec<String>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let kind = meta.file_type();
            let detail = if kind.is_file() {
                fs::read_to_string(&path).unwrap()
            } else {
                format!("{:?}", fs::read_link(&path).ok())
            };
            let (attributes, date) = (meta.file_attributes(), meta.last_write_time());
            let permissions = icacls(&path, &["/L"]);
            all.push(format!(
                "{path:?} {attributes:x} {date} {detail} {permissions}"
            ));
            if kind.is_dir() {
                walk(&path, all);
            }
        }
    }
    let mut all = vec![icacls(dir, &["/L"])];
    walk(dir, &mut all);
    all.sort();
    all.join("\n")
}

struct Fixture {
    _tmp: tempfile::TempDir,
    top: PathBuf,
    base: PathBuf,
    files: PathBuf,
    outside: Outside,
}

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(tmp.path()).unwrap();
    let base = top.join("session");
    let files = base.join("files");
    fs::create_dir_all(&files).unwrap();
    let outside = Outside::create(top.join("outside"));
    Fixture {
        _tmp: tmp,
        top,
        base,
        files,
        outside,
    }
}

impl Fixture {
    fn remove(&self) -> io::Result<usize> {
        remove(&self.base, &["files"])
    }
}

fn set_reparse_point(dir: &Path, data: &[u8]) -> io::Result<()> {
    let dir = OpenOptions::new()
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let mut returned = 0;
    // SAFETY: the handle is valid, and the pointer and size describe `data`.
    check(unsafe {
        DeviceIoControl(
            dir.as_raw_handle(),
            FSCTL_SET_REPARSE_POINT,
            data.as_ptr().cast(),
            data.len() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
        )
    })
}

/// Turns an existing empty folder into a junction without replacing it.
fn turn_into_junction(dir: &Path, target: &Path) -> io::Result<()> {
    let target = target.to_str().unwrap().trim_start_matches(r"\\?\");
    let name: Vec<u16> = format!(r"\??\{target}").encode_utf16().collect();
    let length = name.len() as u16 * 2;
    let mut data = 0xA000_0003u32.to_le_bytes().to_vec();
    for number in [length + 12, 0, 0, length, length + 2, 0] {
        data.extend(number.to_le_bytes());
    }
    data.extend(name.iter().chain(&[0, 0]).flat_map(|c| c.to_le_bytes()));
    set_reparse_point(dir, &data)
}

#[test]
fn removes_every_folder_link_and_nothing_else() {
    let f = fixture();
    let deep = f.files.join("a").join("b");
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("kept.txt"), "kept").unwrap();
    let mut links = Vec::new();
    for (i, folder) in [&f.files, &f.files.join("a"), &deep]
        .into_iter()
        .enumerate()
    {
        for (j, target) in [&f.outside.dir, &deep, &f.top.join("missing")]
            .into_iter()
            .enumerate()
        {
            let open = folder.join(format!("ñ open {i}{j}"));
            junction::create(target, &open).unwrap();
            let closed = folder.join(format!("closed {i}{j}"));
            closed_link(target, &closed);
            links.extend([open, closed]);
        }
    }
    assert_eq!(f.remove().unwrap(), links.len());
    assert!(!links.iter().any(|link| exists(link)));
    assert_eq!(fs::read_to_string(deep.join("kept.txt")).unwrap(), "kept");
    f.outside.assert_intact();
}

#[test]
fn removes_symlinks_to_folders() {
    let f = fixture();
    let link = f.files.join("link");
    match std::os::windows::fs::symlink_dir(&f.outside.dir, &link) {
        Err(e) if std::env::var_os("CI").is_none() => {
            eprintln!("SKIPPED: this account cannot create symlinks ({e})");
            return;
        }
        result => result.unwrap(),
    }
    deny_listing(&link);
    assert_eq!(f.remove().unwrap(), 1);
    assert!(!exists(&link));
    f.outside.assert_intact();
}

/// Following one of these would never end, or would reach the links next to `files`.
#[test]
fn links_to_the_folders_above_are_removed_and_not_followed() {
    let f = fixture();
    let deep = f.files.join("a").join("b");
    fs::create_dir_all(&deep).unwrap();
    let neighbour = f.base.join("jump");
    junction::create(&f.outside.dir, &neighbour).unwrap();
    let targets = [&f.top, &f.base, &f.files, &f.files.join("a"), &deep];
    for (i, target) in targets.into_iter().enumerate() {
        junction::create(target, deep.join(format!("open {i}"))).unwrap();
        closed_link(target, &deep.join(format!("closed {i}")));
    }
    assert_eq!(f.remove().unwrap(), targets.len() * 2);
    assert_eq!(fs::read_dir(&deep).unwrap().count(), 0);
    assert!(exists(&neighbour), "only `files` may be touched");
    f.outside.assert_intact();
}

#[test]
fn a_link_on_the_way_to_the_folder_stops_everything() {
    let f = fixture();
    let link = f.files.join("jump");
    junction::create(&f.outside.dir, &link).unwrap();
    // The chosen folder itself, a folder above it, the base, and a folder above the base.
    assert!(remove(&f.base, &["files", "jump"]).is_err());
    assert!(remove(&f.base, &["files", "jump", "sub"]).is_err());
    junction::create(&f.base, f.top.join("alias")).unwrap();
    assert!(remove(&f.top.join("alias"), &["files"]).is_err());
    junction::create(&f.top, f.top.join("up")).unwrap();
    assert!(remove(&f.top.join("up").join("session"), &["files"]).is_err());
    assert!(remove(&f.base, &[] as &[&str]).is_err());
    assert!(exists(&link));
    f.outside.assert_intact();
}

#[test]
fn other_reparse_points_stay_and_are_not_entered() {
    let f = fixture();
    let other = f.files.join("other");
    fs::create_dir(&other).unwrap();
    // A tag of no known program: tag, length of the data, GUID, data.
    let mut data = 0x0000_1234u32.to_le_bytes().to_vec();
    data.extend([4, 0, 0, 0]);
    data.extend([7; 16]);
    data.extend([1, 2, 3, 4]);
    set_reparse_point(&other, &data).unwrap();
    assert_eq!(f.remove().unwrap(), 0);
    let attributes = fs::symlink_metadata(&other).unwrap().file_attributes();
    assert_ne!(attributes & FILE_ATTRIBUTE_REPARSE_POINT, 0);
}

#[test]
fn a_real_folder_that_denies_listing_keeps_its_permissions() {
    let f = fixture();
    let closed = f.files.join("closed");
    fs::create_dir(&closed).unwrap();
    deny_listing(&closed);
    let before = icacls(&closed, &[]);
    assert_eq!(f.remove().unwrap(), 0);
    assert_eq!(icacls(&closed, &[]), before);
}

#[test]
fn a_folder_replaced_by_a_link_is_not_entered() {
    let f = fixture();
    let folder = f.files.join("folder");
    fs::create_dir(&folder).unwrap();
    let (path, target) = (folder.clone(), f.outside.dir.clone());
    once_at(Step::Open, move || {
        fs::remove_dir(&path).unwrap();
        junction::create(target, &path).unwrap();
    });
    assert_eq!(f.remove().unwrap(), 1);
    assert!(!exists(&folder));
    f.outside.assert_intact();
}

#[test]
fn whatever_replaces_a_link_is_not_deleted() {
    for file in [true, false] {
        let f = fixture();
        let link = f.files.join("jump");
        junction::create(&f.outside.dir, &link).unwrap();
        let path = link.clone();
        once_at(Step::Open, move || {
            fs::remove_dir(&path).unwrap();
            if file {
                fs::write(&path, "new").unwrap();
            } else {
                fs::create_dir(&path).unwrap();
            }
        });
        assert_eq!(f.remove().unwrap(), 0);
        assert!(exists(&link));
        f.outside.assert_intact();
    }
}

/// Between the check and the removal, the link cannot be exchanged for something else.
#[test]
fn a_checked_link_cannot_be_replaced() {
    let f = fixture();
    let (link, moved) = (f.files.join("jump"), f.files.join("moved"));
    junction::create(&f.outside.dir, &link).unwrap();
    let (from, to) = (link.clone(), moved.clone());
    once_at(Step::Remove, move || {
        assert!(fs::rename(&from, &to).is_err());
        assert!(fs::remove_dir(&from).is_err());
    });
    assert_eq!(f.remove().unwrap(), 1);
    assert!(!exists(&link) && !exists(&moved));
    f.outside.assert_intact();
}

#[test]
fn the_folders_above_a_link_cannot_be_moved_away() {
    let f = fixture();
    let a = f.files.join("a");
    fs::create_dir_all(a.join("b")).unwrap();
    junction::create(&f.outside.dir, a.join("b").join("jump")).unwrap();
    let above = [f.base.clone(), f.files.clone(), a.clone(), a.join("b")];
    let elsewhere = f.top.join("elsewhere");
    once_at(Step::Remove, move || {
        for folder in above {
            assert!(fs::rename(&folder, &elsewhere).is_err(), "{folder:?}");
        }
    });
    assert_eq!(f.remove().unwrap(), 1);
    f.outside.assert_intact();
}

/// A folder can become a link while it stays the same folder. A path through it would now lead to
/// the link with the same name outside.
#[test]
fn a_parent_that_turns_into_a_link_is_not_followed() {
    let f = fixture();
    let a = f.files.join("a");
    fs::create_dir(&a).unwrap();
    junction::create(&f.outside.dir, a.join("jump")).unwrap();
    let (parent, target) = (a.clone(), f.outside.dir.clone());
    let mut steps = 0;
    at_each_step(move |step| {
        steps += usize::from(step == Step::Open);
        if step == Step::Open && steps == 2 {
            fs::remove_dir(parent.join("jump")).unwrap();
            turn_into_junction(&parent, &target).unwrap();
            assert!(exists(&parent.join("own.txt")), "it should lead outside");
        }
    });
    assert_eq!(f.remove().unwrap(), 0);
    f.outside.assert_intact();
}

#[test]
fn very_deep_folders_need_little_memory() {
    let f = fixture();
    let mut deep = f.files.clone();
    for _ in 0..1500 {
        deep.push("d");
        fs::create_dir(&deep).unwrap();
    }
    junction::create(&f.outside.dir, deep.join("jump")).unwrap();
    let base = f.base.clone();
    let small = std::thread::Builder::new().stack_size(64 * 1024);
    let cleanup = small.spawn(move || remove(&base, &["files"])).unwrap();
    assert_eq!(cleanup.join().unwrap().unwrap(), 1);
    f.outside.assert_intact();
}

/// More names than fit in one answer from Windows.
#[test]
fn folders_with_many_links_are_cleaned_completely() {
    let f = fixture();
    for i in 0..1000 {
        let name = format!("{i:04} {}", "long name ".repeat(10));
        junction::create(&f.outside.dir, f.files.join(name.trim_end())).unwrap();
    }
    assert_eq!(f.remove().unwrap(), 1000);
    assert_eq!(fs::read_dir(&f.files).unwrap().count(), 0);
    f.outside.assert_intact();
}
