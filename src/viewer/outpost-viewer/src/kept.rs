// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the viewer remembers for this user: names with values, in sections. On
//! Windows in the registry, elsewhere in files beside its other state.

#[cfg(windows)]
pub use registry::{all, get, remove, set};

#[cfg(not(windows))]
pub use files::{all, get, remove, set};

#[cfg(windows)]
mod registry {
    use windows_registry::{CURRENT_USER, Key, Result};

    fn section(section: &str) -> Result<Key> {
        let path = format!("Software\\Outpost\\Viewer\\{section}");
        CURRENT_USER.create(path.trim_end_matches('\\'))
    }

    pub fn get(of: &str, name: &str) -> Option<String> {
        section(of).and_then(|k| k.get_string(name)).ok()
    }

    pub fn all(of: &str) -> Vec<(String, String)> {
        let read = || -> Result<Vec<(String, String)>> {
            let key = section(of)?;
            let known = key.values()?;
            Ok(known
                .filter_map(|(name, value)| Some((name, String::try_from(value).ok()?)))
                .collect())
        };
        read().unwrap_or_default()
    }

    pub fn set(of: &str, name: &str, value: &str) {
        if let Err(e) = section(of).and_then(|k| k.set_string(name, value)) {
            tracing::warn!(error = %e, name, "cannot be remembered");
        }
    }

    pub fn remove(of: &str, name: &str) {
        // There may be nothing to forget.
        let _ = section(of).and_then(|k| k.remove_value(name));
    }
}

#[cfg(not(windows))]
mod files {
    use std::{
        collections::BTreeMap,
        fs, io,
        path::{Path, PathBuf},
    };

    type Values = BTreeMap<String, String>;

    fn file(of: &str) -> PathBuf {
        let name = if of.is_empty() { "Viewer" } else { of };
        let name = name.replace('\\', "-");
        crate::home::state().join(format!("{name}.settings"))
    }

    /// One in each line: the name, a tab, and the value.
    pub fn read(file: &Path) -> Values {
        let text = fs::read_to_string(file).unwrap_or_default();
        let lines = text.lines().filter_map(|line| line.split_once('\t'));
        lines
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    /// Whole or not at all: another viewer may be reading it.
    pub fn write(file: &Path, values: &Values) -> io::Result<()> {
        if let Some(directory) = file.parent() {
            fs::create_dir_all(directory)?;
        }
        let new = file.with_extension(format!("{}.new", std::process::id()));
        let lines = values
            .iter()
            .map(|(name, value)| format!("{name}\t{value}\n"));
        fs::write(&new, lines.collect::<String>())?;
        fs::rename(&new, file)
    }

    pub fn get(of: &str, name: &str) -> Option<String> {
        read(&file(of)).remove(name)
    }

    pub fn all(of: &str) -> Vec<(String, String)> {
        read(&file(of)).into_iter().collect()
    }

    pub fn set(of: &str, name: &str, value: &str) {
        // A folder may have a line break in its name; it is asked for again.
        if value.contains(['\n', '\r']) {
            return;
        }
        let file = file(of);
        let mut values = read(&file);
        values.insert(name.to_owned(), value.to_owned());
        if let Err(e) = write(&file, &values) {
            tracing::warn!(error = %e, name, "cannot be remembered");
        }
    }

    pub fn remove(of: &str, name: &str) {
        let file = file(of);
        let mut values = read(&file);
        if values.remove(name).is_some()
            && let Err(e) = write(&file, &values)
        {
            tracing::warn!(error = %e, name, "cannot be forgotten");
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn what_is_kept_is_there_again() {
            let directory = tempfile::tempdir().unwrap();
            let file = directory.path().join("a").join("b.settings");
            assert!(read(&file).is_empty());
            let values = [("Folder", "C:\\a b\tc"), ("7", "1 2 3 4")];
            let values: Values = values
                .into_iter()
                .map(|(n, v)| (n.to_owned(), v.to_owned()))
                .collect();
            write(&file, &values).unwrap();
            assert_eq!(read(&file), values);
            assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
        }
    }
}
