// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What is in a folder, to choose from.

use std::{fs, path::Path};

use wire::{
    Message,
    remote::{Folder, FolderEntry, ListFolder, MAX_PART_BYTES},
};

use crate::{ns, shown, trouble};

/// The entries of a folder, or the drives, in as many messages as it takes.
/// `start` is where to begin when nobody has said where.
pub fn list(asked: &ListFolder, start: Option<&Path>, drives: &[String]) -> Vec<Folder> {
    let path = match start {
        Some(start) if asked.start => shown(start),
        _ if asked.start => String::new(),
        _ => asked.path.clone(),
    };
    let mut entries = Vec::new();
    let mut why = String::new();
    if path.is_empty() {
        entries.extend(drives.iter().map(|d| FolderEntry {
            name: d.clone(),
            path: d.clone(),
            folder: true,
            size: 0,
            modified: 0,
        }));
    } else {
        match fs::read_dir(&path) {
            Ok(all) => {
                for entry in all.flatten() {
                    // As what it leads to, if it leads anywhere.
                    let Ok(about) = fs::metadata(entry.path()).or_else(|_| entry.metadata()) else {
                        continue;
                    };
                    // One that cannot be written as text cannot be asked for.
                    let Ok(name) = entry.file_name().into_string() else {
                        continue;
                    };
                    entries.push(FolderEntry {
                        name,
                        path: entry.path().to_string_lossy().into_owned(),
                        folder: about.is_dir(),
                        size: if about.is_dir() { 0 } else { about.len() },
                        modified: ns(about.modified()) / 1_000_000_000,
                    });
                }
            }
            Err(e) => why = trouble(&e),
        }
        entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    }
    let parent = Path::new(&path).parent().map(shown).unwrap_or_default();
    let mut parts = vec![Folder::default()];
    let mut room = MAX_PART_BYTES;
    for entry in entries {
        let size = entry.encoded_len() + 8;
        if size > room {
            parts.push(Folder::default());
            room = MAX_PART_BYTES;
        }
        room = room.saturating_sub(size);
        if let Some(part) = parts.last_mut() {
            part.entries.push(entry);
        }
    }
    let count = parts.len();
    for (i, part) in parts.iter_mut().enumerate() {
        part.request = asked.request;
        part.path.clone_from(&path);
        part.parent.clone_from(&parent);
        part.last = i + 1 == count;
        part.trouble.clone_from(&why);
    }
    parts
}
