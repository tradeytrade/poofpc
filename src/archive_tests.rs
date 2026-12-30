//! Hostile archives are made by writing a harmless one and changing its bytes.

use super::*;
use crate::session::tests::symlink_file;
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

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
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("canary.txt"), "alive").unwrap();
    Fixture {
        _tmp: tmp,
        root,
        outside,
    }
}

const SMALL: Limits = Limits {
    archive: 1 << 20,
    entries: 20,
    bytes: 1 << 20,
    ratio: 200,
};

fn v(path: &str) -> VPath {
    VPath::default().join(path).unwrap()
}

impl Fixture {
    fn unzip(&self, archive: &[u8]) -> Result<Summary, ArchiveError> {
        fs::write(self.root.join("a.zip"), archive).unwrap();
        let never = AtomicBool::new(false);
        unzip(
            &self.root,
            &v("a.zip"),
            &v("out"),
            &SMALL,
            &never,
            &mut |_, _| {},
        )
    }

    /// Nothing may be left of a refused archive, inside or outside.
    fn assert_refused(&self, archive: &[u8], what: &str) -> ArchiveError {
        let error = self.unzip(archive).expect_err(what);
        assert_eq!(names(&self.root), ["a.zip"], "{what}");
        assert_eq!(names(&self.outside), ["canary.txt"], "{what}");
        assert_eq!(
            names(self.root.parent().unwrap()),
            ["files", "outside"],
            "{what}"
        );
        assert_eq!(fs::read(self.outside.join("canary.txt")).unwrap(), b"alive");
        error
    }

    fn zip(&self, items: &[&str]) -> Result<Summary, ArchiveError> {
        let items: Vec<_> = items.iter().map(|i| v(i)).collect();
        let never = AtomicBool::new(false);
        zip(
            &self.root,
            &items,
            &v("new.zip"),
            &SMALL,
            &never,
            &mut |_, _| {},
        )
    }
}

fn names(folder: &Path) -> Vec<String> {
    let items = fs::read_dir(folder)
        .unwrap()
        .map(|i| i.unwrap().file_name());
    let mut names: Vec<_> = items.map(|n| n.into_string().unwrap()).collect();
    names.sort();
    names
}

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in files {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// Replaces every occurrence of some bytes with as many others.
fn patched(mut bytes: Vec<u8>, from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let mut found = 0;
    for i in 0..=bytes.len() - from.len() {
        if bytes[i..].starts_with(from) {
            bytes[i..i + to.len()].copy_from_slice(to);
            found += 1;
        }
    }
    assert!(found > 0, "nothing to replace");
    bytes
}

/// An archive with one file whose name is written exactly as given.
fn named(name: &str) -> Vec<u8> {
    let harmless = "Q".repeat(name.len());
    patched(
        archive(&[(&harmless, b"evil")]),
        harmless.as_bytes(),
        name.as_bytes(),
    )
}

/// Changes bytes of the central directory entry of the first file.
fn with_central(mut bytes: Vec<u8>, offset: usize, value: &[u8]) -> Vec<u8> {
    let at = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap() + offset;
    bytes[at..at + value.len()].copy_from_slice(value);
    bytes
}

#[test]
fn files_and_folders_survive_a_round_trip() {
    let f = fixture();
    fs::create_dir_all(f.root.join(r"música\vacía")).unwrap();
    fs::write(f.root.join(r"música\ñandú.txt"), "canción\r\n").unwrap();
    fs::write(f.root.join("top.bin"), [0, 1, 2, 255]).unwrap();
    let made = f.zip(&["música", "top.bin"]).unwrap();
    assert_eq!((made.files, made.bytes), (2, 14));
    let never = AtomicBool::new(false);
    let mut last = (0, 0);
    let out = unzip(
        &f.root,
        &v("new.zip"),
        &v("out"),
        &SMALL,
        &never,
        &mut |d, t| last = (d, t),
    );
    assert_eq!(out.unwrap().files, 2);
    assert_eq!(last, (14, 14));
    let read = |p: &str| fs::read(f.root.join("out").join(p)).unwrap();
    assert_eq!(read(r"música\ñandú.txt"), "canción\r\n".as_bytes());
    assert_eq!(read("top.bin"), [0, 1, 2, 255]);
    assert!(f.root.join(r"out\música\vacía").is_dir());
}

#[test]
fn names_that_leave_the_folder_are_refused_before_anything_is_written() {
    let f = fixture();
    for name in [
        "../evil.txt",
        "a/../../evil.txt",
        "a/../evil.txt",
        r"..\evil.txt",
        r"a\..\..\evil.txt",
        "/evil.txt",
        r"\evil.txt",
        r"\\server\share\evil.txt",
        "//server/share/evil.txt",
        "C:/evil.txt",
        r"C:\evil.txt",
        "C:evil.txt",
        r"\\?\C:\evil.txt",
        "evil.txt:stream",
        "nul",
        "a/con.txt",
        "evil.",
        "evil ",
        "a/ /b",
        "evil\0.txt",
        "ev|il",
        "",
    ] {
        // A harmless file first, to notice an archive that is only refused halfway.
        let mut bytes = named(name);
        assert!(
            matches!(f.assert_refused(&bytes, name), ArchiveError::Name(_)),
            "{name:?}"
        );
        bytes = archive(&[("ok.txt", b"ok"), (&"Q".repeat(name.len().max(1)), b"evil")]);
        if !name.is_empty() {
            bytes = patched(bytes, "Q".repeat(name.len()).as_bytes(), name.as_bytes());
            f.assert_refused(&bytes, name);
        }
    }
}

#[test]
fn links_and_devices_in_an_archive_are_refused() {
    let f = fixture();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let target = f.outside.to_str().unwrap();
    writer
        .add_symlink("link", target, SimpleFileOptions::default())
        .unwrap();
    writer
        .start_file("link/evil.txt", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"evil").unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert!(matches!(
        f.assert_refused(&bytes, "symlink"),
        ArchiveError::Link(_)
    ));

    // Made by Unix (3), with the type of a named pipe, a device, a socket or a link.
    for mode in [0o010644_u32, 0o020644, 0o060644, 0o140644, 0o120777] {
        let bytes = with_central(archive(&[("x", b"evil")]), 5, &[3]);
        let bytes = with_central(bytes, 38, &(mode << 16).to_le_bytes());
        let error = f.assert_refused(&bytes, "special file");
        assert!(
            matches!(error, ArchiveError::Link(_)),
            "{mode:o}: {error:?}"
        );
    }
    // The Windows attribute of a link means nothing here: attributes are never applied.
    let bytes = with_central(archive(&[("x", b"text")]), 5, &[0]);
    let bytes = with_central(bytes, 38, &0x400_u32.to_le_bytes());
    f.unzip(&bytes).unwrap();
    assert_eq!(
        fs::symlink_metadata(f.root.join(r"out\x")).unwrap().len(),
        4
    );
}

#[test]
fn a_target_behind_a_link_is_refused() {
    let f = fixture();
    junction::create(&f.outside, f.root.join("jump")).unwrap();
    fs::write(f.root.join("a.zip"), archive(&[("x", b"evil")])).unwrap();
    let never = AtomicBool::new(false);
    for target in ["jump", r"jump\sub"] {
        let got = unzip(
            &f.root,
            &v("a.zip"),
            &v(target),
            &SMALL,
            &never,
            &mut |_, _| {},
        );
        assert!(got.is_err(), "{target}");
    }
    assert_eq!(names(&f.outside), ["canary.txt"]);
    assert!(f.root.join("jump").exists());
}

#[test]
fn zip_bombs_are_refused() {
    let f = fixture();
    let zeros = vec![0; 900_000];
    assert!(matches!(
        f.assert_refused(&archive(&[("z", &zeros)]), "ratio"),
        ArchiveError::Bomb
    ));

    // Within the ratio, but too much altogether.
    let noise: Vec<u8> = (0..600_000_u32)
        .flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    let parts = [("a", &noise[..700_000]), ("b", &noise[700_000..1_400_000])];
    let bytes = archive(&parts);
    let roomy = Limits {
        archive: 10 << 20,
        ..SMALL
    };
    fs::write(f.root.join("a.zip"), &bytes).unwrap();
    let never = AtomicBool::new(false);
    let got = unzip(
        &f.root,
        &v("a.zip"),
        &v("out"),
        &roomy,
        &never,
        &mut |_, _| {},
    );
    assert!(matches!(got, Err(ArchiveError::TooLarge)), "{got:?}");

    let many: Vec<_> = (0..21).map(|i| format!("f{i}")).collect();
    let many: Vec<_> = many.iter().map(|n| (n.as_str(), &b""[..])).collect();
    assert!(matches!(
        f.assert_refused(&archive(&many), "count"),
        ArchiveError::TooMany
    ));
}

#[test]
fn an_archive_that_lies_about_its_size_is_stopped() {
    let f = fixture();
    let content = vec![b'x'; 5_000];
    let bytes = archive(&[("ok.txt", b"ok"), ("liar.txt", &content)]);
    // The size appears in the local header or data descriptor and in the central directory.
    let bytes = patched(bytes, &5_000_u32.to_le_bytes(), &10_u32.to_le_bytes());
    // The zip library notices it as well, and is the first to do so.
    let error = f.assert_refused(&bytes, "lie");
    assert!(matches!(error, ArchiveError::Damaged | ArchiveError::Bomb));
}

#[test]
fn a_file_over_the_size_limit_is_refused_even_with_little_in_it() {
    let f = fixture();
    let never = AtomicBool::new(false);
    let bytes = archive(&[("a.txt", b"small")]);
    fs::write(f.root.join("a.zip"), &bytes).unwrap();
    for (short, fits) in [(1, false), (0, true)] {
        let limits = Limits {
            archive: bytes.len() as u64 - short,
            ..SMALL
        };
        let (from, to) = (v("a.zip"), v("size"));
        let got = unzip(&f.root, &from, &to, &limits, &never, &mut |_, _| {});
        assert_eq!(got.is_ok(), fits, "{got:?}");
        assert!(fits || matches!(got, Err(ArchiveError::TooLarge)));
        assert_eq!(f.root.join("size").exists(), fits);
    }
}

#[test]
fn entries_that_share_their_data_are_refused() {
    let f = fixture();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file("one", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(&[7; 1000]).unwrap();
    writer.shallow_copy_file("one", "two").unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert!(matches!(
        f.assert_refused(&bytes, "overlap"),
        ArchiveError::Bomb
    ));
}

#[test]
fn git_settings_cannot_arrive_in_an_archive() {
    let f = fixture();
    for name in [
        ".git/config",
        "project/.GIT/hooks/pre-commit",
        "git~1/config",
    ] {
        let bytes = archive(&[("ok.txt", b"ok"), (name, b"[core]")]);
        let error = f.assert_refused(&bytes, name);
        assert!(
            matches!(error, ArchiveError::Fs(FsError::GitInternal)),
            "{name}: {error:?}"
        );
    }
}

#[test]
fn names_that_only_differ_in_case_are_refused() {
    let f = fixture();
    let bytes = archive(&[("Read.me", b"1"), ("read.ME", b"2")]);
    assert!(matches!(
        f.assert_refused(&bytes, "case"),
        ArchiveError::Name(_)
    ));
    // A file that is also a folder.
    f.assert_refused(&archive(&[("a", b"1"), ("a/b", b"2")]), "file and folder");
}

#[test]
fn damaged_and_encrypted_archives_leave_nothing_behind() {
    let f = fixture();
    let good = archive(&[("a.txt", &[b'a'; 3000]), ("b.txt", b"second")]);
    assert!(f.unzip(&good).is_ok());
    fs::remove_dir_all(f.root.join("out")).unwrap();
    f.assert_refused(b"this is not a zip file", "text");
    f.assert_refused(&[], "empty");
    f.assert_refused(&good[..good.len() / 2], "cut");
    // Wrong content for the checksum.
    f.assert_refused(
        &patched(archive(&[("a", b"stored?")]), b"a", b"b")[..20],
        "short",
    );
    let crc = good.windows(4).position(|w| w == b"PK\x01\x02").unwrap() + 16;
    let mut wrong = good.clone();
    wrong[crc] ^= 0xff;
    f.assert_refused(&wrong, "checksum");
    let locked = with_central(good, 8, &[1]);
    assert!(matches!(
        f.assert_refused(&locked, "encrypted"),
        ArchiveError::Encrypted
    ));
}

#[test]
fn an_existing_target_is_never_touched() {
    let f = fixture();
    fs::create_dir(f.root.join("out")).unwrap();
    fs::write(f.root.join(r"out\mine.txt"), "mine").unwrap();
    let got = f.unzip(&archive(&[("mine.txt", b"theirs")]));
    assert!(matches!(got, Err(ArchiveError::Fs(FsError::Exists))));
    assert_eq!(fs::read(f.root.join(r"out\mine.txt")).unwrap(), b"mine");

    fs::write(f.root.join("new.zip"), "mine").unwrap();
    assert!(matches!(
        f.zip(&["out"]),
        Err(ArchiveError::Fs(FsError::Exists))
    ));
    assert_eq!(fs::read(f.root.join("new.zip")).unwrap(), b"mine");
}

#[test]
fn cancelling_leaves_nothing_behind() {
    let f = fixture();
    fs::write(f.root.join("a.zip"), archive(&[("a", b"1"), ("b", b"2")])).unwrap();
    let cancel = AtomicBool::new(false);
    let stop = &mut |_, _| cancel.store(true, Ordering::Relaxed);
    let got = unzip(&f.root, &v("a.zip"), &v("out"), &SMALL, &cancel, stop);
    assert!(
        matches!(got, Err(ArchiveError::Fs(FsError::Cancelled))),
        "{got:?}"
    );
    assert_eq!(names(&f.root), ["a.zip"]);
    let got = zip(
        &f.root,
        &[v("a.zip")],
        &v("new.zip"),
        &SMALL,
        &cancel,
        &mut |_, _| {},
    );
    assert!(
        matches!(got, Err(ArchiveError::Fs(FsError::Cancelled))),
        "{got:?}"
    );
    assert_eq!(names(&f.root), ["a.zip"]);
}

#[test]
fn zipping_leaves_out_links_git_data_and_the_archive_itself() {
    let f = fixture();
    fs::create_dir_all(f.root.join(r"p\.git")).unwrap();
    fs::write(f.root.join(r"p\.git\config"), "[core]").unwrap();
    fs::write(f.root.join(r"p\a.txt"), "a").unwrap();
    junction::create(&f.outside, f.root.join(r"p\jump")).unwrap();
    let symlinks = usize::from(symlink_file(
        &f.outside.join("canary.txt"),
        &f.root.join(r"p\s"),
    ));
    let made = f.zip(&["."]).unwrap();
    assert_eq!((made.files, made.left_out), (1, 2 + symlinks));
    let never = AtomicBool::new(false);
    unzip(
        &f.root,
        &v("new.zip"),
        &v("out"),
        &SMALL,
        &never,
        &mut |_, _| {},
    )
    .unwrap();
    assert_eq!(names(&f.root.join(r"out\p")), ["a.txt"]);
    // A link that is named directly is an error.
    fs::remove_file(f.root.join("new.zip")).unwrap();
    assert!(f.zip(&[r"p\jump"]).is_err());
    assert!(!f.root.join("new.zip").exists());
}

#[test]
fn zipping_too_much_is_refused() {
    let f = fixture();
    fs::write(f.root.join("big"), vec![1; (1 << 20) + 1]).unwrap();
    assert!(matches!(f.zip(&["big"]), Err(ArchiveError::TooLarge)));
    fs::create_dir(f.root.join("many")).unwrap();
    for i in 0..21 {
        fs::write(f.root.join(format!(r"many\{i}")), "").unwrap();
    }
    assert!(matches!(f.zip(&["many"]), Err(ArchiveError::TooMany)));
    assert!(!f.root.join("new.zip").exists());
}
