// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a technician signs in with on this device: kept here, sealed by the
//! system for this technician, and only ever typed.
//!
//! Neither the server nor any viewer can have it back. The server says whose
//! session it is in the order it signs, so a viewer cannot claim to be somebody
//! else.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use wire::{CredentialsKept, Message, remote::StoreCredentials};
use zeroize::{Zeroize, Zeroizing};

use crate::stage::Stage;

/// More than Windows takes anywhere, in bytes.
const LONGEST: usize = 1024;

fn folder_in(state: &Path) -> PathBuf {
    state.join("credentials")
}

/// Removes everybody's.
pub fn forget_all(state: &Path) {
    match fs::remove_dir_all(folder_in(state)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            tracing::error!(error = %e, "cannot remove the stored credentials");
        }
        _ => {}
    }
}

/// Whose there are.
pub fn kept(state: &Path) -> CredentialsKept {
    let files = fs::read_dir(folder_in(state)).into_iter().flatten();
    let names = files.flatten().map(|f| f.file_name());
    let mut user_ids: Vec<_> = names.filter_map(|n| n.into_string().ok()).collect();
    user_ids.sort();
    // One is written beside its place first.
    user_ids.retain(|id| is_id(id));
    CredentialsKept { user_ids }
}

/// It is a file's name.
fn is_id(id: &str) -> bool {
    (1..=36).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Forgets what a message about them said.
pub fn wipe(credentials: &mut StoreCredentials) {
    credentials.user.zeroize();
    credentials.password.zeroize();
    credentials.domain.zeroize();
}

/// One technician's.
pub struct Credentials {
    stage: Arc<dyn Stage>,
    folder: PathBuf,
    user_id: String,
    /// One thing after the other.
    turn: Mutex<()>,
}

impl Credentials {
    pub fn new(stage: Arc<dyn Stage>, state: &Path, user_id: &str) -> Self {
        Self {
            stage,
            folder: folder_in(state),
            user_id: user_id.into(),
            turn: Mutex::default(),
        }
    }

    fn turn(&self) -> MutexGuard<'_, ()> {
        self.turn.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn file(&self) -> Result<PathBuf, String> {
        let id = &self.user_id;
        // An older server does not say it at all.
        if !is_id(id) {
            return Err("the server does not say whose session this is".into());
        }
        Ok(self.folder.join(id))
    }

    pub fn are_stored(&self) -> bool {
        self.file().is_ok_and(|f| f.exists())
    }

    /// Instead of those there were.
    pub fn store(&self, mut given: StoreCredentials) -> Result<(), String> {
        let stored = self.keep(&given);
        wipe(&mut given);
        stored
    }

    fn keep(&self, given: &StoreCredentials) -> Result<(), String> {
        if given.user.trim().is_empty() || given.password.is_empty() {
            return Err("a user name and a password are needed".into());
        }
        let all = [&given.user, &given.password, &given.domain];
        if all.iter().any(|s| s.len() > LONGEST) {
            return Err("they are too long".into());
        }
        // Each is one line of a prompt.
        if all.iter().any(|s| s.contains(char::is_control)) {
            return Err("they have characters that cannot be typed".into());
        }
        let _turn = self.turn();
        let file = self.file()?;
        let text = Zeroizing::new(given.encode_to_vec());
        let sealed = self
            .stage
            .seal(&text, &self.user_id)
            .map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.folder)
            .and_then(|()| link::write_private(&file, &sealed))
            .map_err(|e| e.to_string())
    }

    /// To be typed at once, and wiped.
    pub fn open(&self) -> Result<StoreCredentials, String> {
        let _turn = self.turn();
        let sealed = fs::read(self.file()?).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => "none are stored".into(),
            _ => e.to_string(),
        })?;
        let opened = self.stage.unseal(&sealed, &self.user_id);
        let text = Zeroizing::new(opened.map_err(|e| e.to_string())?);
        StoreCredentials::decode(text.as_slice()).map_err(|e| e.to_string())
    }

    pub fn forget(&self) -> Result<(), String> {
        let _turn = self.turn();
        match fs::remove_file(self.file()?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use crate::{Desk, Held, InProcess, Pretend};

    fn given(password: &str) -> StoreCredentials {
        StoreCredentials {
            user: "anna".into(),
            password: password.into(),
            domain: "HOME".into(),
        }
    }

    #[test]
    fn each_has_their_own_and_nobody_can_read_them() {
        let stage: Arc<dyn Stage> = Arc::new(InProcess::new(Arc::new(Pretend {
            desk: Desk::of(&[(320, 180)]),
            input: input::Recorder::default(),
            held: Held::default(),
            clipboard: input::clipboard::Pretend::default(),
            ..Pretend::default()
        })));
        let dir = tempfile::tempdir().unwrap();
        let of = |id: &str| Credentials::new(stage.clone(), dir.path(), id);
        let (anna, ben) = (of("0a"), of("0b"));
        assert!(!anna.are_stored() && anna.open().is_err());
        anna.store(given("hunter2 hunter2")).unwrap();
        anna.store(given("another one")).unwrap();
        assert!(anna.are_stored() && !ben.are_stored());
        assert_eq!(kept(dir.path()).user_ids, ["0a"]);
        assert_eq!(anna.open().unwrap(), given("another one"));
        let file = dir.path().join("credentials/0a");
        let sealed = fs::read(&file).unwrap();
        assert!(!sealed.windows(7).any(|w| w == b"another"));
        // Not even by putting the one's in the other's place.
        fs::copy(&file, dir.path().join("credentials/0b")).unwrap();
        assert!(ben.open().is_err());
        ben.forget().unwrap();
        ben.forget().unwrap();
        assert!(anna.are_stored() && !ben.are_stored());
        for wrong in ["", "tab\tbed", "line\nbreak"] {
            assert!(anna.store(given(wrong)).is_err(), "{wrong:?}");
        }
        assert_eq!(anna.open().unwrap(), given("another one"));
        for id in ["", "../device", "0a/.."] {
            assert!(of(id).store(given("x")).is_err(), "{id:?}");
        }
        assert!(!format!("{:?}", given("secret")).contains("secret"));
        forget_all(dir.path());
        assert!(!anna.are_stored() && kept(dir.path()).user_ids.is_empty());
        forget_all(dir.path());
    }
}
