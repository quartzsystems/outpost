// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Asking Windows' management service, for what nothing else tells.

#![allow(unsafe_code)]

use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::{VARIANT, VT_BOOL, VT_EMPTY, VT_NULL},
        Wmi::{
            IWbemClassObject, IWbemLocator, WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY,
            WBEM_FLAG_RETURN_IMMEDIATELY, WbemLocator,
        },
    },
    core::{BSTR, HSTRING, PCWSTR, Result},
};

/// How long one answer may take, in milliseconds.
const PATIENCE: i32 = 20_000;
/// More than anything asked for here has.
const MOST: usize = 100;

/// The `fields` of every object of `class`, as text: "true" and "false", and
/// empty for those that are not set. `Err` says why Windows gave no answer.
pub fn ask<const N: usize>(
    namespace: &str,
    class: &str,
    fields: [&str; N],
) -> std::result::Result<Vec<[String; N]>, String> {
    // COM is set up for a thread, and this one's caller may have done so in
    // another way.
    std::thread::scope(|s| {
        s.spawn(|| {
            let _com = Com::start().map_err(|e| e.to_string())?;
            // An error is an object of COM's, too: only its words leave here.
            query(namespace, class, fields).map_err(|e| e.to_string())
        })
        .join()
        .unwrap_or_else(|_| Err("the question failed".to_owned()))
    })
}

struct Com;

impl Com {
    fn start() -> Result<Self> {
        // SAFETY: no reserved pointer; `Drop` balances each call that did not
        // fail.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: made only after this thread's call of `CoInitializeEx`
        // succeeded, and dropped on the same thread after all COM objects.
        unsafe { CoUninitialize() };
    }
}

/// Needs COM on this thread.
fn query<const N: usize>(
    namespace: &str,
    class: &str,
    fields: [&str; N],
) -> Result<Vec<[String; N]>> {
    let none = BSTR::new();
    // SAFETY: COM runs on this thread, and the class has this interface.
    let locator: IWbemLocator =
        unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }?;
    // SAFETY: a call of a live object, whose arguments outlive it.
    let services = unsafe {
        locator.ConnectServer(
            &BSTR::from(namespace),
            &none,
            &none,
            &none,
            WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
            &none,
            None,
        )
    }?;
    // SAFETY: `services` is a live proxy; no name and no credentials are given.
    unsafe {
        CoSetProxyBlanket(
            &services,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }?;
    let question = format!("select {} from {class}", fields.join(","));
    // SAFETY: a call of a live object, whose arguments outlive it.
    let answers = unsafe {
        services.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(question),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )
    }?;
    let mut found = Vec::new();
    while found.len() < MOST {
        let mut next = [None];
        let mut count = 0;
        // SAFETY: `next` has room for the one object asked for, and both are
        // live for the call.
        unsafe { answers.Next(PATIENCE, &mut next, &raw mut count) }.ok()?;
        let [Some(object)] = next else { break };
        found.push(fields.map(|f| field(&object, f)));
    }
    Ok(found)
}

fn field(object: &IWbemClassObject, name: &str) -> String {
    let mut value = VARIANT::default();
    // SAFETY: a live object, a string that outlives the call, and a VARIANT
    // that is empty before it and dropped by its own type.
    if unsafe { object.Get(&HSTRING::from(name), 0, &raw mut value, None, None) }.is_err() {
        return String::new();
    }
    match value.vt() {
        VT_NULL | VT_EMPTY => String::new(),
        VT_BOOL => bool::try_from(&value).unwrap_or(false).to_string(),
        _ => BSTR::try_from(&value)
            .map(|t| t.to_string())
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_answers() {
        let systems = ask(
            r"root\cimv2",
            "Win32_OperatingSystem",
            ["Caption", "Primary"],
        )
        .unwrap();
        assert_eq!(systems.len(), 1);
        assert!(systems[0][0].contains("Windows"), "{systems:?}");
        assert_eq!(systems[0][1], "true");
        assert!(ask(r"root\cimv2", "Win32_NoSuchThing", ["Name"]).is_err());
    }
}
