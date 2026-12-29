// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! A printer whose pages come as files. It is added to the computer, so this
//! is for CI's runners. The system account holds it, as on a device: nobody
//! else may read what was printed.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread::sleep,
    time::{Duration, Instant},
};

use service::printer::{self, NAME, Printer};

const TASK: &str = "OutpostPrinterTest";

fn powershell(script: &str) -> String {
    let done = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        // Another PowerShell's modules are of no use to this one.
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stdout).trim().to_owned();
    let trouble = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{script}: {said} {trouble}");
    said
}

fn in_data(name: &str) -> PathBuf {
    Path::new(&std::env::var_os("ProgramData").unwrap()).join(name)
}

/// As the agent's own: nobody who prints may look into it.
fn state() -> PathBuf {
    in_data("OutpostPrinterTest")
}

/// Where the printer has its files.
fn folder() -> PathBuf {
    state().join("printing")
}

/// Where the system account tells of them.
fn told() -> PathBuf {
    in_data("OutpostPrinterTestTold")
}

/// Printers and ports of ours that Windows has.
fn there() -> (String, String) {
    let printers = format!("@(Get-Printer | Where-Object Name -eq '{NAME}').Count");
    let ports = format!(
        "@(Get-PrinterPort | Where-Object Name -like '{}*').Count",
        folder().display()
    );
    (powershell(&printers), powershell(&ports))
}

/// Waits until this is told, whole.
fn hear(what: &str) -> Vec<u8> {
    let (file, trouble) = (told().join(what), told().join("trouble"));
    let since = Instant::now();
    loop {
        if let Ok(heard) = fs::read(&file) {
            return heard;
        }
        if let Ok(trouble) = fs::read_to_string(&trouble) {
            panic!("waiting for {what}: {trouble}");
        }
        if since.elapsed() > Duration::from_secs(90) {
            let jobs = format!("Get-PrintJob -PrinterName '{NAME}' | Format-List | Out-String");
            panic!("{what} did not come: {}", powershell(&jobs));
        }
        sleep(Duration::from_millis(100));
    }
}

fn tell(what: &str, data: &[u8]) {
    let half = told().join(format!("{what}.half"));
    fs::write(&half, data).unwrap();
    fs::rename(&half, told().join(what)).unwrap();
}

/// A job by its number: its pages and the document.
fn job(number: u32) -> (u32, Vec<u8>) {
    let pdf = hear(&format!("{number}.pdf"));
    assert!(pdf.starts_with(b"%PDF"), "{number}");
    let end = &pdf[pdf.len().saturating_sub(16)..];
    assert!(end.windows(5).any(|w| w == b"%%EOF"), "{number}");
    let pages = String::from_utf8(hear(&format!("{number}.pages"))).unwrap();
    (pages.parse().unwrap(), pdf)
}

fn hold() -> Result<(), String> {
    let said = |e: std::io::Error| e.to_string();
    let mut printer = Printer::add(&folder()).map_err(said)?;
    tell("ready", b"");
    let mut number = 0;
    while !told().join("stop").exists() {
        if let Some(job) = printer.look().map_err(said)? {
            number += 1;
            tell(&format!("{number}.pages"), job.pages.to_string().as_bytes());
            tell(
                &format!("{number}.pdf"),
                &fs::read(&job.file).map_err(said)?,
            );
            fs::remove_file(&job.file).map_err(said)?;
        }
        sleep(Duration::from_millis(200));
    }
    let since = Instant::now();
    drop(printer);
    tell("gone", format!("{:?}", since.elapsed()).as_bytes());
    while !told().join("again").exists() {
        sleep(Duration::from_millis(100));
    }
    // Left behind by somebody who could not take it away.
    std::mem::forget(Printer::add(&folder()).map_err(said)?);
    tell("left", b"");
    while !told().join("remove").exists() {
        sleep(Duration::from_millis(100));
    }
    printer::remove(&folder()).map_err(said)?;
    tell("removed", b"");
    Ok(())
}

/// The other half of the test below, which has the system account run it.
#[test]
#[ignore = "run by the other one"]
fn the_system_account_holds_it() {
    if let Err(why) = hold() {
        tell("trouble", why.as_bytes());
    }
}

#[test]
fn what_is_printed_comes_whole_and_nothing_is_left() {
    if std::env::var_os("OUTPOST_TEST_PRINTER").is_none() {
        eprintln!("skipped: OUTPOST_TEST_PRINTER is not set");
        return;
    }
    if let Err(why) = printer::can_print() {
        // It says so instead of failing halfway.
        eprintln!("skipped: {why}");
        return;
    }
    let _ = fs::remove_dir_all(told());
    fs::create_dir(told()).unwrap();
    fs::create_dir(state()).unwrap();
    powershell(&format!(
        "icacls '{}' /inheritance:r /grant '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Null",
        state().display()
    ));
    powershell(&format!(
        "$a = New-ScheduledTaskAction -Execute '{}' \
             -Argument '--exact the_system_account_holds_it --ignored'; \
         Register-ScheduledTask {TASK} -Action $a -User SYSTEM -RunLevel Highest -Force | Out-Null; \
         Start-ScheduledTask {TASK}",
        std::env::current_exe().unwrap().display()
    ));
    hear("ready");
    assert_eq!(there(), ("1".into(), "1".into()));
    // Three at once, of which each waits for the one before to be taken.
    let print = format!("1..3 | ForEach-Object {{ \"page $_\" | Out-Printer -Name '{NAME}' }}");
    powershell(&print);
    let three: Vec<_> = (1..=3).map(job).collect();
    assert!(three.iter().all(|(pages, _)| *pages == 1));
    assert!(three[0].1 != three[1].1 && three[1].1 != three[2].1);
    // More pages than one.
    powershell(&format!("1..200 | Out-Printer -Name '{NAME}'"));
    assert!(job(4).0 > 1);
    // Somebody who is no administrator prints as well, twice.
    powershell(&format!(
        "$ErrorActionPreference = 'Stop';\
         $p = 'Aa1-' + [guid]::NewGuid().ToString('N').Substring(0, 10);\
         $s = ConvertTo-SecureString $p -AsPlainText -Force;\
         New-LocalUser outpostprints -Password $s | Out-Null;\
         Add-LocalGroupMember Users outpostprints;\
         $c = New-Object pscredential(\"$env:COMPUTERNAME\\outpostprints\", $s);\
         $what = \"'one' | Out-Printer -Name '{NAME}'; 'two' | Out-Printer -Name '{NAME}'\";\
         $e = [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($what));\
         $r = Start-Process powershell -Credential $c -WorkingDirectory C:\\ -PassThru \
             -ArgumentList '-NoProfile', '-NonInteractive', '-EncodedCommand', $e;\
         if (-not $r.WaitForExit(60000)) {{ throw 'it hangs' }}"
    ));
    job(5);
    job(6);
    powershell("Remove-LocalUser outpostprints");
    // One that nobody may have taken does not hold it up.
    powershell(&format!("'left' | Out-Printer -Name '{NAME}'"));
    tell("stop", b"");
    let took = String::from_utf8(hear("gone")).unwrap();
    eprintln!("taken away in {took}");
    assert_eq!(there(), ("0".into(), "0".into()));
    assert!(!folder().exists());
    tell("again", b"");
    hear("left");
    assert_eq!(there(), ("1".into(), "1".into()));
    tell("remove", b"");
    hear("removed");
    assert_eq!(there(), ("0".into(), "0".into()));
    assert!(!folder().exists());
    powershell(&format!("Unregister-ScheduledTask {TASK} -Confirm:$false"));
    fs::remove_dir_all(told()).unwrap();
    fs::remove_dir(state()).unwrap();
}
