//! Removes folder links so that a failed deletion can be tried again. Windows itself creates links
//! that nobody may list, and `remove_dir_all` stops at them.
//!
//! Nothing here follows a link. Every item is opened by its name inside its folder, which is already
//! open, and never by a whole path. An open folder cannot be renamed or deleted, so what is being
//! cleaned cannot move elsewhere meanwhile.

use std::fs::OpenOptions;
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null;
use windows_sys::Wdk::Foundation::OBJECT_ATTRIBUTES;
use windows_sys::Wdk::Storage::FileSystem::{
    FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_REPARSE_POINT, FILE_SYNCHRONOUS_IO_NONALERT,
    NtCreateFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_NO_MORE_FILES, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING,
};
use windows_sys::Win32::Storage::FileSystem::*;

/// Junctions (which share their tag with folders where a drive is mounted) and symlinks.
const LINK_TAGS: [u32; 2] = [0xA000_0003, 0xA000_000C];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Folder,
    /// A junction or a symlink to a folder.
    Link,
    Other,
}

/// Removes the folder links below the folder `inside`, given as names starting at `base`, and
/// returns how many it removed. `base` must be the final path of a real folder. Whatever cannot be
/// opened, or is anything else, stays as it is.
pub fn remove(base: &Path, inside: &[impl AsRef<str>]) -> io::Result<usize> {
    // Kept open until the end, like every folder on the way.
    let mut above = vec![open_base(base)?];
    for name in inside {
        let name: Vec<u16> = name.as_ref().encode_utf16().collect();
        let folder = open(&above[above.len() - 1], &name, FILE_LIST_DIRECTORY)?;
        if kind(&folder)? != Kind::Folder {
            return Err(io::Error::other("not a real folder"));
        }
        above.push(folder);
    }
    let Some(top) = above.pop().filter(|_| !inside.is_empty()) else {
        return Err(io::Error::other("no folder chosen"));
    };
    let mut removed = 0;
    // A list instead of recursion, because folders can be nested thousands of levels deep.
    let mut open_folders = vec![(subfolders(&top)?, top)];
    while let Some((names, folder)) = open_folders.last_mut() {
        let Some(name) = names.pop() else {
            open_folders.pop();
            continue;
        };
        step(Step::Open);
        if let Some(next) = enter(folder, &name) {
            open_folders.push(next);
        } else if remove_link(folder, &name).is_ok_and(|done| done) {
            removed += 1;
        }
    }
    Ok(removed)
}

fn enter(parent: &OwnedHandle, name: &[u16]) -> Option<(Vec<Vec<u16>>, OwnedHandle)> {
    let folder = open(parent, name, FILE_LIST_DIRECTORY).ok()?;
    if kind(&folder).ok()? != Kind::Folder {
        return None;
    }
    Some((subfolders(&folder).ok()?, folder))
}

fn remove_link(parent: &OwnedHandle, name: &[u16]) -> io::Result<bool> {
    let link = open(parent, name, DELETE)?;
    if kind(&link)? != Kind::Link {
        return Ok(false);
    }
    step(Step::Remove);
    let flags = FILE_DISPOSITION_FLAG_DELETE
        | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
        | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE;
    let info = FILE_DISPOSITION_INFO_EX { Flags: flags };
    // SAFETY: the handle is valid, and the pointer and size describe `info`.
    check(unsafe {
        SetFileInformationByHandle(
            link.as_raw_handle(),
            FileDispositionInfoEx,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
        )
    })?;
    Ok(true)
}

/// The only open by path. A link anywhere in the path would make the final path a different one.
fn open_base(path: &Path) -> io::Result<OwnedHandle> {
    let folder: OwnedHandle = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?
        .into();
    let expected: Vec<u16> = path.as_os_str().encode_wide().collect();
    let mut found = vec![0u16; expected.len() + 1];
    // SAFETY: the handle is valid, and the pointer and length describe `found`.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            folder.as_raw_handle(),
            found.as_mut_ptr(),
            found.len() as u32,
            FILE_NAME_NORMALIZED,
        )
    };
    found.truncate(length as usize);
    if kind(&folder)? != Kind::Folder || found != expected {
        return Err(io::Error::other("not a real folder"));
    }
    Ok(folder)
}

/// Opens the folder or folder link `name` itself, directly inside `parent`. Nobody can rename or
/// delete it while it is open.
fn open(parent: &OwnedHandle, name: &[u16], access: u32) -> io::Result<OwnedHandle> {
    let bytes = u16::try_from(size_of_val(name)).map_err(io::Error::other)?;
    let name = UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: name.as_ptr().cast_mut(),
    };
    let object = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..Default::default()
    };
    let mut handle = std::ptr::null_mut();
    let mut status = Default::default();
    // SAFETY: every pointer refers to a value that outlives the call, `parent` is a valid handle,
    // and Windows does not write to the name.
    let result = unsafe {
        NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &object,
            &mut status,
            null(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            FILE_OPEN,
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            null(),
            0,
        )
    };
    if result < 0 {
        // SAFETY: this only converts a number.
        let code = unsafe { RtlNtStatusToDosError(result) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: the call succeeded, so this is a new handle that nobody else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn kind(item: &OwnedHandle) -> io::Result<Kind> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: the handle is valid, and the pointer and size describe `info`.
    check(unsafe {
        GetFileInformationByHandleEx(
            item.as_raw_handle(),
            FileAttributeTagInfo,
            (&raw mut info).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    })?;
    let has = |attribute| info.FileAttributes & attribute != 0;
    Ok(if !has(FILE_ATTRIBUTE_DIRECTORY) {
        Kind::Other
    } else if !has(FILE_ATTRIBUTE_REPARSE_POINT) {
        Kind::Folder
    } else if LINK_TAGS.contains(&info.ReparseTag) {
        Kind::Link
    } else {
        Kind::Other
    })
}

/// The names of the folders and folder links in an open folder.
fn subfolders(folder: &OwnedHandle) -> io::Result<Vec<Vec<u16>>> {
    const NAME: usize = offset_of!(FILE_FULL_DIR_INFO, FileName);
    let mut names = Vec::new();
    let mut buffer = vec![0u64; 8 * 1024];
    loop {
        // SAFETY: the handle is valid, and the pointer and size describe `buffer`.
        let result = check(unsafe {
            GetFileInformationByHandleEx(
                folder.as_raw_handle(),
                FileFullDirectoryInfo,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer[..]) as u32,
            )
        });
        match result {
            Err(e) if e.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) => return Ok(names),
            other => other?,
        }
        let mut entry = buffer.as_ptr().cast::<u8>();
        loop {
            // SAFETY: Windows filled the buffer with aligned entries. Each one holds its name and
            // the distance to the next, which is 0 in the last.
            let (attributes, next, name) = unsafe {
                let info = entry.cast::<FILE_FULL_DIR_INFO>();
                let length = (*info).FileNameLength as usize / 2;
                let name = std::slice::from_raw_parts(entry.add(NAME).cast::<u16>(), length);
                ((*info).FileAttributes, (*info).NextEntryOffset, name)
            };
            let dots = name.iter().all(|c| *c == u16::from(b'.')) && name.len() <= 2;
            if attributes & FILE_ATTRIBUTE_DIRECTORY != 0 && !dots {
                names.push(name.to_vec());
            }
            if next == 0 {
                break;
            }
            // SAFETY: see above.
            entry = unsafe { entry.add(next as usize) };
        }
    }
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Moments at which the tests change the disk or kill the process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub enum Step {
    Open,
    Remove,
}

#[cfg(not(test))]
fn step(_: Step) {}

#[cfg(test)]
use tests::step;

#[cfg(test)]
#[path = "links_tests.rs"]
pub mod tests;
