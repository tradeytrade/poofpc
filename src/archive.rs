//! Zip files. What an archive says about itself is checked completely before anything is written.

use crate::fsops::{self, Delete, FsError};
use crate::git::free_disk_space;
use crate::vpath::VPath;
use std::collections::HashSet;
use std::io::{BufReader, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

pub struct Limits {
    /// The size of the zip file itself.
    pub archive: u64,
    pub entries: usize,
    /// Everything unpacked together.
    pub bytes: u64,
    /// How many times larger the content may be than its compressed form.
    pub ratio: u64,
}

pub const LIMITS: Limits = Limits {
    archive: 1 << 30,
    entries: 50_000,
    bytes: 2 << 30,
    ratio: 200,
};

#[derive(Debug)]
pub enum ArchiveError {
    Fs(FsError),
    /// A name that would not stay inside the folder, or that Windows cannot store.
    Name(String),
    /// A link or a special file.
    Link(String),
    Damaged,
    Encrypted,
    TooMany,
    TooLarge,
    Bomb,
    DiskFull,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub files: usize,
    pub bytes: u64,
    /// Links and `.git` folders that were not packed.
    pub left_out: usize,
}

impl From<FsError> for ArchiveError {
    fn from(e: FsError) -> Self {
        ArchiveError::Fs(e)
    }
}

type Progress<'a> = &'a mut dyn FnMut(u64, u64);

impl From<zip::result::ZipError> for ArchiveError {
    fn from(_: zip::result::ZipError) -> Self {
        ArchiveError::Damaged
    }
}

/// Space that has to stay free on the disk.
const RESERVE: u64 = 1 << 30;

struct Item {
    index: usize,
    path: VPath,
    is_dir: bool,
    size: u64,
}

/// Unpacks into the folder `target`, which must not exist yet. After any problem it is gone again.
pub fn unzip(
    root: &Path,
    archive: &VPath,
    target: &VPath,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: Progress,
) -> Result<Summary, ArchiveError> {
    let file = fsops::open(root, archive)?;
    let size = file.metadata().map_err(FsError::from)?.len();
    if size > limits.archive {
        return Err(ArchiveError::TooLarge);
    }
    fsops::check_new(root, target)?;
    let mut archive = ZipArchive::new(BufReader::new(file))?;
    let items = inspect(&mut archive, target, limits)?;
    let total = items.iter().map(|i| i.size).sum();
    if free_disk_space(root).is_some_and(|free| free < total + RESERVE) {
        return Err(ArchiveError::DiskFull);
    }
    fsops::create_folder(root, target)?;
    let result = unpack(root, &mut archive, &items, total, cancel, progress);
    if result.is_err() {
        // The folder did not exist before, so everything in it is our own.
        let _ = fsops::delete(root, target, Delete::Any);
    }
    result
}

/// Checks everything that the archive announces.
fn inspect(
    archive: &mut ZipArchive<impl Read + Seek>,
    target: &VPath,
    limits: &Limits,
) -> Result<Vec<Item>, ArchiveError> {
    if archive.len() > limits.entries {
        return Err(ArchiveError::TooMany);
    }
    let mut items = Vec::new();
    let mut known = HashSet::new();
    let (mut packed, mut unpacked) = (0_u64, 0_u64);
    for index in 0..archive.len() {
        // `raw` also works for encrypted files.
        let file = archive.by_index_raw(index)?;
        let name = file.name()?.into_owned();
        let (path, is_dir) = place(target, &name)?;
        if is_special(&file) {
            return Err(ArchiveError::Link(name));
        }
        if file.encrypted() {
            return Err(ArchiveError::Encrypted);
        }
        if !known.insert(path.to_string().to_lowercase()) {
            return Err(ArchiveError::Name(name));
        }
        packed = packed.saturating_add(file.compressed_size());
        unpacked = unpacked.saturating_add(file.size());
        items.push(Item {
            index,
            path,
            is_dir,
            size: file.size(),
        });
    }
    if archive.has_duplicate_names() {
        return Err(ArchiveError::Damaged);
    }
    const HARMLESS: u64 = 100_000;
    if unpacked > HARMLESS && unpacked / packed.max(1) > limits.ratio
        || archive.has_overlapping_entries()?
    {
        return Err(ArchiveError::Bomb);
    }
    if unpacked > limits.bytes {
        return Err(ArchiveError::TooLarge);
    }
    Ok(items)
}

/// Where an entry belongs, and whether it is a folder. Every part must be a plain name.
fn place(target: &VPath, name: &str) -> Result<(VPath, bool), ArchiveError> {
    const DEEPEST: usize = 64;
    let refuse = || ArchiveError::Name(name.to_owned());
    let plain = name.strip_suffix(['/', '\\']);
    let mut path = target.clone();
    for (depth, part) in plain.unwrap_or(name).split(['/', '\\']).enumerate() {
        if part == "." || part == ".." || depth == DEEPEST {
            return Err(refuse());
        }
        path = path.child(part).map_err(|_| refuse())?;
    }
    Ok((path, plain.is_some()))
}

/// Links, devices and pipes, as Unix or Windows mark them.
fn is_special(file: &zip::read::ZipFile<impl Read>) -> bool {
    const TYPE: u32 = 0o170000;
    const FOLDER: u32 = 0o040000;
    const FILE: u32 = 0o100000;
    let kind = file.unix_mode().unwrap_or(0) & TYPE;
    file.is_symlink() || ![0, FOLDER, FILE].contains(&kind)
}

fn unpack(
    root: &Path,
    archive: &mut ZipArchive<impl Read + Seek>,
    items: &[Item],
    total: u64,
    cancel: &AtomicBool,
    progress: Progress,
) -> Result<Summary, ArchiveError> {
    let mut summary = Summary::default();
    for item in items {
        let folder = if item.is_dir {
            Some(item.path.clone())
        } else {
            item.path.parent()
        };
        if let Some(folder) = folder
            && !fsops::is_folder(root, &folder)
        {
            fsops::create_folder(root, &folder)?;
        }
        if item.is_dir {
            continue;
        }
        let mut from = archive.by_index(item.index)?;
        let mut to = fsops::create_file(root, &item.path)?;
        // One byte more than announced is enough to notice a lie.
        let mut from = (&mut from).take(item.size + 1);
        let before = summary.bytes;
        pour(&mut from, &mut to, cancel, &mut |bytes| {
            summary.bytes += bytes;
            progress(summary.bytes, total);
        })?;
        if summary.bytes - before != item.size {
            return Err(ArchiveError::Bomb);
        }
        summary.files += 1;
    }
    Ok(summary)
}

/// Copies everything in small parts, so that it can be cancelled.
fn pour(
    from: &mut impl Read,
    to: &mut impl Write,
    cancel: &AtomicBool,
    each: &mut dyn FnMut(u64),
) -> Result<(), ArchiveError> {
    let mut buffer = vec![0; 256 << 10];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FsError::Cancelled.into());
        }
        let count = from.read(&mut buffer).map_err(|_| ArchiveError::Damaged)?;
        if count == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..count]).map_err(FsError::from)?;
        each(count as u64);
    }
}

/// Packs files and folders into the new file `out`. After any problem it is gone again.
pub fn zip(
    root: &Path,
    items: &[VPath],
    out: &VPath,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: Progress,
) -> Result<Summary, ArchiveError> {
    fsops::check_new(root, out)?;
    let mut summary = Summary::default();
    let (files, total) = collect(root, items, limits, cancel, &mut summary)?;
    let file = fsops::create_file(root, out)?;
    let result = pack(root, &files, total, file, cancel, progress, &mut summary);
    if let Err(e) = result {
        let _ = fsops::delete(root, out, Delete::File);
        return Err(e);
    }
    Ok(summary)
}

struct Source {
    path: VPath,
    /// The name inside the archive. Folders end with `/`.
    name: String,
}

fn collect(
    root: &Path,
    items: &[VPath],
    limits: &Limits,
    cancel: &AtomicBool,
    summary: &mut Summary,
) -> Result<(Vec<Source>, u64), ArchiveError> {
    let mut files = Vec::new();
    let mut total = 0_u64;
    let mut add = |path: &VPath, skip: usize, is_dir: bool, size: u64| {
        let end = if is_dir { "/" } else { "" };
        files.push(Source {
            path: path.clone(),
            name: path.parts()[skip..].join("/") + end,
        });
        total += size;
        if files.len() > limits.entries {
            return Err(ArchiveError::TooMany);
        }
        if total > limits.bytes {
            return Err(ArchiveError::TooLarge);
        }
        Ok(())
    };
    for item in items {
        // The names in the archive start with the item itself.
        let skip = item.parts().len().saturating_sub(1);
        if fsops::is_folder(root, item) {
            if !item.is_root() {
                add(item, skip, true, 0)?;
            }
            fsops::walk(root, item, cancel, &mut |path, entry| {
                if entry.is_link || entry.name.eq_ignore_ascii_case(".git") {
                    summary.left_out += 1;
                    return Ok(false);
                }
                add(path, skip, entry.is_dir, entry.size)?;
                Ok::<_, ArchiveError>(true)
            })?;
        } else {
            let file = fsops::open(root, item)?;
            let size = file.metadata().map_err(FsError::from)?.len();
            add(item, skip, false, size)?;
        }
    }
    Ok((files, total))
}

fn pack(
    root: &Path,
    files: &[Source],
    total: u64,
    out: std::fs::File,
    cancel: &AtomicBool,
    progress: Progress,
    summary: &mut Summary,
) -> Result<(), ArchiveError> {
    let mut writer = ZipWriter::new(std::io::BufWriter::new(out));
    let options = SimpleFileOptions::default();
    for file in files {
        if let Some(folder) = file.name.strip_suffix('/') {
            writer.add_directory(folder, options)?;
            continue;
        }
        writer.start_file(&file.name, options)?;
        let mut from = fsops::open(root, &file.path)?;
        pour(&mut from, &mut writer, cancel, &mut |bytes| {
            summary.bytes += bytes;
            progress(summary.bytes, total);
        })?;
        summary.files += 1;
    }
    writer.finish()?.flush().map_err(FsError::from)?;
    Ok(())
}

#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
