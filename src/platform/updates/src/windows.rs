// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Windows Update, through the Windows Update Agent and the registry.
//!
//! Nothing here chooses where updates come from: that stays whatever the
//! device was set up with, Microsoft Update or a WSUS server.

use std::{collections::HashMap, io, path::PathBuf, process::Command};

use patching::{Classification, Kb, State};
use service::{Service, State as ServiceState};
use windows::{
    Win32::{
        Foundation::{DECIMAL, VARIANT_BOOL, VARIANT_FALSE, VARIANT_TRUE},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            UpdateAgent::{
                IUpdate, IUpdate2, IUpdate3, IUpdateCollection, IUpdateInstaller2, IUpdateSession,
                OperationResultCode, UpdateCollection, UpdateSession, orcSucceeded,
                orcSucceededWithErrors, utDriver,
            },
        },
    },
    core::{BSTR, HRESULT, Interface},
};
use windows_registry::{Key as RegistryKey, LOCAL_MACHINE, Type};

use crate::{Failure, Found, Key, Outcome, Setting, Update, UpdateId, Updater, Value, Watch};

const POLICY: &str = r"SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";

/// There while updates wait for a restart, and while parts of Windows do.
const RESTART_KEYS: [&str; 2] = [
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
];

const FILE_NOT_FOUND: HRESULT = HRESULT::from_win32(2);

const SERVICE: Service = Service {
    program: "",
    windows_name: "wuauserv",
    label: "",
    title: "Windows Update",
    description: "",
};

impl From<windows::core::Error> for Failure {
    fn from(error: windows::core::Error) -> Self {
        Self::new(error.code().0, words(error.code().0, &error.message()))
    }
}

impl From<windows_result::Error> for Failure {
    fn from(error: windows_result::Error) -> Self {
        Self::new(error.code().0, words(error.code().0, &error.message()))
    }
}

/// What an error means. Windows itself has no words for those of its updater.
fn words(code: i32, message: &str) -> String {
    let known = match code.cast_unsigned() {
        0x8024_0016 => "Another installation is running.",
        0x8024_0017 => "The update does not apply to this device.",
        0x8024_0020 => "The update needs someone to be signed in.",
        0x8024_0022 => "None of the updates could be installed.",
        0x8024_0024 => "There are no updates to install.",
        0x8024_0044 => "Only an administrator may do this.",
        0x8024_000B => "It was cancelled.",
        0x8024_001E => "The Windows Update service was stopped.",
        0x8024_002E => "Access to Windows Update is switched off on this device.",
        0x8024_401C | 0x8024_4022 | 0x8024_4023 => "The update server did not answer in time.",
        0x8024_402C => "The update server's name could not be found.",
        0x8024_4017 | 0x8024_4018 => "The update server refused access.",
        0x8024_4019 => "The update server does not have what was asked for.",
        0x8024_0438 | 0x8024_500C => "The update server could not be reached.",
        0x8024_8007 => "The update is not in Windows Update's records any more.",
        0x8024_200D => "The update must be downloaded again.",
        0x800F_0922 | 0x800F_0923 => "Windows could not finish the update.",
        0x800F_081F => "Files the update needs are missing.",
        0x8007_0422 => "The Windows Update service is disabled.",
        0x8007_0643 => "The update's installer failed.",
        0x8007_2EE2 => "The update server did not answer in time.",
        0x8007_2EE7 => "The update server's name could not be found.",
        0x8007_2EFD | 0x8007_2EFE => "The update server could not be reached.",
        _ => "",
    };
    if !known.is_empty() {
        known.to_owned()
    } else if message.trim().is_empty() {
        format!("Windows gave the error 0x{:08X}.", code.cast_unsigned())
    } else {
        message.trim().to_owned()
    }
}

/// COM on this thread, for as long as this lives. What it gave must be
/// dropped before it.
struct Com;

impl Com {
    #[allow(unsafe_code)]
    fn start() -> Result<Self, Failure> {
        // SAFETY: no reserved pointer; `Drop` balances each call that did not fail.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: this thread's call of `CoInitializeEx` in `start` succeeded.
        unsafe { CoUninitialize() };
    }
}

pub struct Windows {
    root: fn() -> &'static RegistryKey,
    policy: String,
}

impl Windows {
    pub fn new() -> Self {
        Self {
            root: || LOCAL_MACHINE,
            policy: POLICY.to_owned(),
        }
    }

    fn path(&self, key: Key) -> String {
        match key {
            Key::Policy => self.policy.clone(),
            Key::Automatic => format!(r"{}\AU", self.policy),
        }
    }

    fn open(&self, key: Key) -> Result<Option<RegistryKey>, Failure> {
        found((self.root)().open(self.path(key)))
    }
}

/// Tells what is not there from what cannot be read.
fn found<T>(result: windows_registry::Result<T>) -> Result<Option<T>, Failure> {
    match result {
        Ok(it) => Ok(Some(it)),
        Err(e) if e.code().0 == FILE_NOT_FOUND.0 => Ok(None),
        Err(e) => Err(e.into()),
    }
}

#[allow(unsafe_code)]
fn session() -> Result<IUpdateSession, Failure> {
    // SAFETY: COM runs on this thread, which `Com` in the callers sees to,
    // and the class is one that has this interface.
    let session: IUpdateSession =
        unsafe { CoCreateInstance(&UpdateSession, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: a call of a live object with a string that outlives it.
    unsafe { session.SetClientApplicationID(&BSTR::from("Outpost")) }?;
    Ok(session)
}

/// The updates that `criteria` name. Off line, from what Windows learned the
/// last time.
#[allow(unsafe_code)]
fn search(session: &IUpdateSession, criteria: &str, online: bool) -> Result<Vec<IUpdate>, Failure> {
    // SAFETY: calls of live objects, whose arguments outlive them; `get_Item`
    // is given numbers below `Count`.
    unsafe {
        let searcher = session.CreateUpdateSearcher()?;
        searcher.SetOnline(truth(online))?;
        let result = searcher.Search(&BSTR::from(criteria))?;
        worked(result.ResultCode()?, 0)?;
        let updates = result.Updates()?;
        (0..updates.Count()?)
            .map(|n| Ok(updates.get_Item(n)?))
            .collect()
    }
}

fn worked(code: OperationResultCode, error: i32) -> Result<(), Failure> {
    if code == orcSucceeded || (code == orcSucceededWithErrors && error >= 0) {
        Ok(())
    } else {
        let message = HRESULT(error).message();
        let known = if error == 0 { "" } else { &message };
        Err(Failure::new(
            error,
            match known {
                "" if error == 0 => "Windows gave no reason.".to_owned(),
                known => words(error, known),
            },
        ))
    }
}

const fn truth(is: bool) -> VARIANT_BOOL {
    if is { VARIANT_TRUE } else { VARIANT_FALSE }
}

#[allow(unsafe_code)]
fn id_of(update: &IUpdate) -> windows::core::Result<UpdateId> {
    // SAFETY: calls of live objects.
    unsafe {
        let identity = update.Identity()?;
        Ok(UpdateId {
            id: identity.UpdateID()?.to_string().to_ascii_lowercase(),
            revision: identity.RevisionNumber()?,
        })
    }
}

/// What Windows calls the classification, by its id.
fn classification(id: &str) -> Option<Classification> {
    Some(match id.to_ascii_lowercase().as_str() {
        "0fa1201d-4330-4fa8-8ae9-b877473b6441" => Classification::SecurityUpdates,
        "e6cf1350-c01b-414d-a61f-263d14d133b4" => Classification::CriticalUpdates,
        "ebfc1fc5-71a4-4f7b-9aca-3b9a503104a0" => Classification::Drivers,
        "b54e7d24-7add-428f-8b75-90a396fa584f" => Classification::FeaturePacks,
        "28bc880e-0592-4cbf-8f95-c79b17911d5f" => Classification::UpdateRollups,
        "b4832bd8-e735-4761-8daf-37f882276dab" => Classification::Tools,
        "3689bdc8-b205-4af4-8d4a-a63924c5e9d5" => Classification::FeatureUpdates,
        // Updates, definition updates and service packs.
        "cd5ffd1e-e932-4e3a-bf74-18bf0b1bbd83"
        | "e0789628-ce08-4437-be74-2495b842f43b"
        | "68c5b0a3-d1a6-4553-ae49-01d3a7827828" => Classification::Updates,
        _ => return None,
    })
}

#[allow(unsafe_code)]
fn classification_of(update: &IUpdate) -> windows::core::Result<Classification> {
    // SAFETY: calls of live objects; `get_Item` is given numbers below `Count`.
    unsafe {
        let categories = update.Categories()?;
        for n in 0..categories.Count()? {
            let id = categories.get_Item(n)?.CategoryID()?.to_string();
            if let Some(c) = classification(&id) {
                return Ok(c);
            }
        }
        Ok(if update.Type()? == utDriver {
            Classification::Drivers
        } else {
            Classification::Updates
        })
    }
}

/// Seconds since 1970 of a day counted from the end of 1899.
#[allow(clippy::cast_possible_truncation)]
fn seconds(date: f64) -> Option<i64> {
    let seconds = (date - 25_569.0) * 86_400.0;
    (seconds.is_finite() && seconds > 0.0).then(|| seconds.round() as i64)
}

/// A whole number of bytes, however it is written.
#[allow(unsafe_code)]
fn bytes(size: &DECIMAL) -> u64 {
    // SAFETY: both unions hold plain numbers, for which any bits are valid.
    let (scale, low) = unsafe { (size.Anonymous1.Anonymous.scale, size.Anonymous2.Lo64) };
    if size.Hi32 != 0 {
        return 0;
    }
    low / 10_u64.saturating_pow(scale.into())
}

/// An update that is optional is offered to people and not installed by
/// Windows itself. Previews of next month's updates are such.
#[allow(unsafe_code)]
fn is_optional(update: &IUpdate) -> bool {
    update
        .cast::<IUpdate3>()
        // SAFETY: a call of a live object.
        .and_then(|u| unsafe { u.BrowseOnly() })
        .is_ok_and(VARIANT_BOOL::as_bool)
}

#[allow(unsafe_code)]
fn describe(update: &IUpdate) -> windows::core::Result<Option<Found>> {
    let classification = classification_of(update)?;
    // SAFETY: calls of live objects; `get_Item` is given 0 only if `Count`
    // is more.
    unsafe {
        let restart_needed = update
            .cast::<IUpdate2>()
            .and_then(|u| u.RebootRequired())
            .is_ok_and(VARIANT_BOOL::as_bool);
        let state = if restart_needed {
            State::RestartNeeded
        } else if update.IsInstalled()?.as_bool() {
            State::Installed
        } else {
            State::Needed
        };
        // Drivers and new versions of Windows are often only offered; both
        // are left to a person unless a policy says otherwise.
        if state == State::Needed
            && !matches!(
                classification,
                Classification::Drivers | Classification::FeatureUpdates
            )
            && is_optional(update)
        {
            return Ok(None);
        }
        let kbs = update.KBArticleIDs()?;
        let kb = if kbs.Count()? > 0 {
            kbs.get_Item(0)?.to_string().parse::<Kb>().ok()
        } else {
            None
        };
        // Its own link often leads to a general page.
        let support_url = kb.map_or_else(
            || update.SupportUrl().unwrap_or_default().to_string(),
            |Kb(n)| format!("https://support.microsoft.com/help/{n}"),
        );
        Ok(Some(Found {
            update: Update {
                id: id_of(update)?,
                kb,
                title: update.Title()?.to_string(),
                classification,
                severity: update.MsrcSeverity().unwrap_or_default().to_string(),
                released: update.LastDeploymentChangeTime().ok().and_then(seconds),
                size: update.MaxDownloadSize().map_or(0, |size| bytes(&size)),
                // Installed ones may not say.
                needs_restart: update
                    .InstallationBehavior()
                    .and_then(|b| b.RebootBehavior())
                    .is_ok_and(|b| b.0 != 0),
                support_url: Some(support_url)
                    .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                    .unwrap_or_default(),
            },
            state,
            downloaded: update.IsDownloaded()?.as_bool(),
        }))
    }
}

fn assess(online: bool) -> Result<Vec<Found>, Failure> {
    let _com = Com::start()?;
    let session = session()?;
    let mut all: HashMap<UpdateId, Found> = HashMap::new();
    for update in search(
        &session,
        "(IsInstalled=0 and IsHidden=0) or IsInstalled=1",
        online,
    )? {
        if let Some(found) = describe(&update)? {
            all.insert(found.update.id.clone(), found);
        }
    }
    let mut all: Vec<_> = all.into_values().collect();
    all.sort_by(|a, b| a.update.id.cmp(&b.update.id));
    Ok(all)
}

/// A collection of just this one. One at a time, an install can be stopped
/// before the next, and those that must be alone are.
#[allow(unsafe_code)]
fn alone(update: &IUpdate) -> Result<IUpdateCollection, Failure> {
    // SAFETY: COM runs on this thread, or there would be no `update`; the
    // class is one that has this interface, and its objects are live.
    unsafe {
        let one: IUpdateCollection =
            CoCreateInstance(&UpdateCollection, None, CLSCTX_INPROC_SERVER)?;
        one.Add(update)?;
        Ok(one)
    }
}

#[allow(unsafe_code)]
fn download(session: &IUpdateSession, update: &IUpdate) -> Result<Outcome, Failure> {
    let done = Outcome::Done {
        restart_needed: false,
    };
    // SAFETY: calls of live objects; there is a result 0, as there is one
    // update.
    unsafe {
        if update.IsDownloaded()?.as_bool() {
            return Ok(done);
        }
        if !update.EulaAccepted()?.as_bool() {
            update.AcceptEula()?;
        }
        let downloader = session.CreateUpdateDownloader()?;
        downloader.SetUpdates(&alone(update)?)?;
        let result = downloader.Download()?.GetUpdateResult(0)?;
        worked(result.ResultCode()?, result.HResult()?)?;
    }
    Ok(done)
}

#[allow(unsafe_code)]
fn install(session: &IUpdateSession, update: &IUpdate) -> Result<Outcome, Failure> {
    download(session, update)?;
    // SAFETY: as in `download`.
    unsafe {
        let installer = session.CreateUpdateInstaller()?;
        installer
            .cast::<IUpdateInstaller2>()?
            .SetForceQuiet(VARIANT_TRUE)?;
        if installer.RebootRequiredBeforeInstallation()?.as_bool() {
            return Err(Failure::new(
                0,
                "The device must be restarted before it can install this.",
            ));
        }
        installer.SetUpdates(&alone(update)?)?;
        let result = installer.Install()?.GetUpdateResult(0)?;
        worked(result.ResultCode()?, result.HResult()?)?;
        Ok(Outcome::Done {
            restart_needed: result.RebootRequired()?.as_bool(),
        })
    }
}

/// Does `act` with each of the updates that the device still needs.
fn each(
    updates: &[UpdateId],
    watch: &mut dyn Watch,
    act: fn(&IUpdateSession, &IUpdate) -> Result<Outcome, Failure>,
) -> Result<(), Failure> {
    let _com = Com::start()?;
    let session = session()?;
    let mut needed = HashMap::new();
    for update in search(&session, "IsInstalled=0", false)? {
        needed.insert(id_of(&update)?, update);
    }
    for id in updates {
        if watch.may_start(id) {
            let result = needed
                .get(id)
                .map_or(Ok(Outcome::NotNeeded), |update| act(&session, update));
            watch.finished(id, result);
        }
    }
    Ok(())
}

impl Updater for Windows {
    fn assess(&self) -> Result<Vec<Found>, Failure> {
        assess(true)
    }

    fn download(&self, updates: &[UpdateId], watch: &mut dyn Watch) -> Result<(), Failure> {
        each(updates, watch, download)
    }

    fn install(&self, updates: &[UpdateId], watch: &mut dyn Watch) -> Result<(), Failure> {
        each(updates, watch, install)
    }

    fn restart_pending(&self) -> Result<bool, Failure> {
        for key in RESTART_KEYS {
            if found(LOCAL_MACHINE.open(key))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn restart(&self) -> Result<(), Failure> {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        let program = PathBuf::from(root).join(r"System32\shutdown.exe");
        // A restart, now, whatever is open; "planned, to install updates".
        let status = Command::new(program)
            .args(["/r", "/f", "/t", "0", "/d", "p:2:17"])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status.code().unwrap_or(1)).into())
        }
    }

    fn read(&self, setting: Setting) -> Result<Option<Value>, Failure> {
        let Some(key) = self.open(setting.key())? else {
            return Ok(None);
        };
        Ok(found(key.get_value(setting.name()))?.map(|v| Value {
            kind: v.ty().into(),
            data: v.to_vec(),
        }))
    }

    fn write(&self, setting: Setting, value: Option<&Value>) -> Result<(), Failure> {
        if let Some(value) = value {
            (self.root)().create(self.path(setting.key()))?.set_bytes(
                setting.name(),
                Type::from(value.kind),
                &value.data,
            )?;
        } else if self.open(setting.key())?.is_some() {
            let key = (self.root)()
                .options()
                .read()
                .write()
                .open(self.path(setting.key()))?;
            found(key.remove_value(setting.name()))?;
        }
        Ok(())
    }

    fn has_key(&self, key: Key) -> Result<bool, Failure> {
        Ok(self.open(key)?.is_some())
    }

    fn remove_empty_key(&self, key: Key) -> Result<(), Failure> {
        let Some(open) = self.open(key)? else {
            return Ok(());
        };
        let empty = open.keys()?.next().is_none() && open.values()?.next().is_none();
        drop(open);
        if empty {
            found((self.root)().remove_tree(self.path(key)))?;
        }
        Ok(())
    }

    fn reload(&self) -> Result<(), Failure> {
        let failed = |e: service::Error| Failure::new(0, e.to_string());
        // Stopped, it reads its settings when Windows next starts it.
        if SERVICE.state().map_err(failed)? == ServiceState::Running {
            SERVICE.stop().map_err(failed)?;
            SERVICE.start().map_err(failed)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use windows_registry::CURRENT_USER;

    use super::*;

    /// In a place of the test's own: what is tried here must not reach the
    /// machine's updater.
    #[test]
    fn settings_are_kept_as_they_were() {
        let base = format!(r"SOFTWARE\Outpost Test {}", std::process::id());
        let here = Windows {
            root: || CURRENT_USER,
            policy: format!(r"{base}\WindowsUpdate"),
        };
        CURRENT_USER.create(&base).unwrap();
        let odd = Value {
            kind: 2,
            data: "%TEMP%\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect(),
        };
        for setting in Setting::ALL {
            assert_eq!(here.read(setting).unwrap(), None);
            here.write(setting, None).unwrap();
            assert!(!here.has_key(setting.key()).unwrap());
        }
        for value in [Value::number(7), odd] {
            here.write(Setting::NoAutoUpdate, Some(&value)).unwrap();
            assert_eq!(here.read(Setting::NoAutoUpdate).unwrap(), Some(value));
        }
        here.remove_empty_key(Key::Automatic).unwrap();
        here.remove_empty_key(Key::Policy).unwrap();
        assert!(here.has_key(Key::Automatic).unwrap());
        here.write(Setting::NoAutoUpdate, None).unwrap();
        assert_eq!(here.read(Setting::NoAutoUpdate).unwrap(), None);
        here.remove_empty_key(Key::Automatic).unwrap();
        here.remove_empty_key(Key::Policy).unwrap();
        assert!(!here.has_key(Key::Policy).unwrap());
        CURRENT_USER.remove_tree(&base).unwrap();
    }

    #[test]
    fn what_windows_says_is_understood() {
        assert_eq!(seconds(25_569.5), Some(43_200));
        assert_eq!(seconds(0.0), None);
        assert_eq!(
            classification("E0789628-CE08-4437-BE74-2495B842F43B"),
            Some(Classification::Updates)
        );
        assert_eq!(
            words(0x8024_402C_u32.cast_signed(), ""),
            "The update server's name could not be found."
        );
        assert_eq!(words(-1, " "), "Windows gave the error 0xFFFFFFFF.");
        assert!(worked(orcSucceeded, 0).is_ok());
        assert_eq!(
            worked(OperationResultCode(4), 0).unwrap_err().text,
            "Windows gave no reason."
        );
        Windows::new().restart_pending().unwrap();
    }

    /// Reads what Windows knows already, asks no server and changes nothing.
    /// Slow, and it depends on the machine: CI asks for it on its own.
    #[test]
    #[ignore = "asks this machine's Windows Update"]
    fn this_machine_can_be_assessed() {
        let found = assess(false).unwrap();
        for f in &found {
            println!("{f:?}");
            assert_eq!(f.update.id.id.len(), 36);
            assert!(!f.update.title.is_empty());
            assert!(f.update.released.is_none_or(|t| t > 946_684_800));
        }
        println!("{} updates", found.len());
    }
}
