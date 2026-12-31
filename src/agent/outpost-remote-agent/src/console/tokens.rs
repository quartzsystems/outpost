// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What people at Wayland desktops want remembered: that Outpost may show
//! theirs. Each account has its own, and only root can read them.

use std::{
    fs, io,
    io::Write as _,
    os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _},
    path::{Path, PathBuf},
};

/// More than any desktop gives.
const LONGEST: usize = 4096;

pub struct Tokens(PathBuf);

impl Tokens {
    pub fn of_state(state: &Path) -> Self {
        Self(state.join("desktops"))
    }

    pub fn of(&self, uid: u32) -> Option<String> {
        let token = fs::read_to_string(self.0.join(uid.to_string())).ok()?;
        (!token.is_empty()).then_some(token)
    }

    /// Empty: forgets what there was.
    pub fn keep(&self, uid: u32, token: &str) -> io::Result<()> {
        let path = self.0.join(uid.to_string());
        if token.is_empty() {
            return match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        // It goes through an environment.
        if token.len() > LONGEST || token.contains('\0') {
            return Err(io::ErrorKind::InvalidData.into());
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.0)?;
        let new = path.with_extension("new");
        let mut options = fs::OpenOptions::new();
        let options = options.write(true).create(true).truncate(true).mode(0o600);
        let mut file = options.open(&new)?;
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        fs::rename(new, path)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    #[test]
    fn each_account_has_its_own_which_nobody_else_can_read() {
        let state = tempfile::tempdir().unwrap();
        let tokens = Tokens::of_state(state.path());
        assert_eq!(tokens.of(1000), None);
        tokens.keep(1000, "").unwrap();
        tokens.keep(1000, "one").unwrap();
        tokens.keep(1001, "other").unwrap();
        tokens.keep(1000, "two").unwrap();
        assert_eq!(tokens.of(1000).as_deref(), Some("two"));
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&tokens.0), 0o700);
        assert_eq!(mode(&tokens.0.join("1000")), 0o600);
        tokens.keep(1000, "").unwrap();
        assert_eq!(tokens.of(1000), None);
        assert_eq!(tokens.of(1001).as_deref(), Some("other"));
        assert!(tokens.keep(1000, "a\0b").is_err());
    }
}
