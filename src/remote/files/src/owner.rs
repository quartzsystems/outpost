// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whose a file is that was put into somebody's folder. On Windows folders see
//! to that. Elsewhere it would be the agent's, and whoever has the folder could
//! only look at it.

use std::{fs::File, io, path::Path};

/// Gives a file that was just made there to whom the folder around it belongs.
///
/// The owner of a folder may put something else in its place at any moment.
/// So nothing here goes by a path twice: the folder is opened, and what was made
/// changes hands only if it is in that very one.
#[cfg(unix)]
pub fn give(made: &File, place: &Path) -> io::Result<()> {
    use rustix::{
        fs::{AtFlags, Gid, Mode, OFlags, Uid, fchown, fstat, open, statat},
        io::Errno,
    };

    let (Some(folder), Some(name)) = (place.parent(), place.file_name()) else {
        return Ok(());
    };
    let how = OFlags::DIRECTORY | OFlags::RDONLY | OFlags::CLOEXEC;
    let folder = open(folder, how, Mode::empty())?;
    let (around, ours) = (fstat(&folder)?, fstat(made)?);
    if (around.st_uid, around.st_gid) == (ours.st_uid, ours.st_gid) {
        return Ok(());
    }
    let there = statat(&folder, name, AtFlags::SYMLINK_NOFOLLOW)?;
    if (there.st_dev, there.st_ino) != (ours.st_dev, ours.st_ino) {
        return Err(io::Error::other("somebody else has put something there"));
    }
    let (owner, group) = (Uid::from_raw(around.st_uid), Gid::from_raw(around.st_gid));
    match fchown(made, Some(owner), Some(group)) {
        // Only root may give something away. What anybody else makes is theirs
        // already. Some disks know no owners.
        Err(Errno::PERM | Errno::NOTSUP) => Ok(()),
        done => Ok(done?),
    }
}

/// The same with a folder.
#[cfg(unix)]
pub fn give_folder(place: &Path) -> io::Result<()> {
    give(&File::open(place)?, place)
}

#[cfg(windows)]
pub fn give(_made: &File, _place: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
pub fn give_folder(_place: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::{
        fs,
        os::unix::fs::{MetadataExt, chown, symlink},
    };

    use super::*;

    /// Only root can give anything away: elsewhere this shows only that nothing
    /// is refused.
    #[test]
    fn it_belongs_to_whom_the_folder_does() {
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("theirs");
        fs::create_dir(&theirs).unwrap();
        let is_root = fs::metadata(&theirs).unwrap().uid() == 0;
        if is_root {
            chown(&theirs, Some(1234), Some(4321)).unwrap();
        }
        let owner = |p: &Path| {
            let about = fs::symlink_metadata(p).unwrap();
            (about.uid(), about.gid())
        };
        let place = theirs.join("file");
        give(&File::create_new(&place).unwrap(), &place).unwrap();
        assert_eq!(owner(&place), owner(&theirs));
        let folder = theirs.join("folder");
        fs::create_dir(&folder).unwrap();
        give_folder(&folder).unwrap();
        assert_eq!(owner(&folder), owner(&theirs));
        if !is_root {
            return;
        }
        // Another folder is in its place by now, or a link to one.
        let ours = dir.path().join("ours");
        fs::create_dir(&ours).unwrap();
        let made = File::create_new(ours.join("file")).unwrap();
        assert!(give(&made, &place).is_err());
        let link = theirs.join("link");
        symlink(&ours, &link).unwrap();
        assert!(give_folder(&link).is_err());
        assert_eq!(owner(&ours).0, 0);
        assert_eq!(owner(&ours.join("file")).0, 0);
    }
}
