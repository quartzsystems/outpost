// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! On a Mac the viewer is a bundle, which somebody drags out of its disk image.
//! macOS knows from what is written in it that it opens links. It is signed as a
//! whole, so a newer one takes the place of all of it.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};

use super::Ready;

/// What tells macOS that a program is there, without waiting for the Finder.
const REGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/\
                        LaunchServices.framework/Support/lsregister";
const ELSEWHERE: &str = "/download/viewer/macos";

/// Whether a link came, and has a viewer of its own by now.
static OPENED: AtomicBool = AtomicBool::new(false);

fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(std::env::temp_dir)
}

pub fn state() -> PathBuf {
    home().join("Library/Application Support/Outpost")
}

/// The bundle that this program is in, if it is in one.
fn bundle(program: &Path) -> Option<&Path> {
    let inside = program.parent()?.parent()?;
    let bundle = inside.parent()?;
    let is = inside.file_name() == Some(OsStr::new("Contents"))
        && bundle.extension() == Some(OsStr::new("app"));
    is.then_some(bundle)
}

/// Whether it runs from its disk image, or from where macOS shows a program that
/// was downloaded and not moved yet.
fn is_passing(bundle: &Path) -> bool {
    bundle.starts_with("/Volumes")
        || bundle
            .components()
            .any(|c| c.as_os_str() == "AppTranslocation")
}

fn may_write(directory: &Path) -> bool {
    let test = directory.join(format!(".outpost-{}", std::process::id()));
    let done = fs::create_dir(&test).is_ok();
    let _ = fs::remove_dir(test);
    done
}

/// Where a newer one is to be fetched by hand, if this one may not be replaced.
pub fn by_hand(program: &Path) -> Option<&'static str> {
    let directory = bundle(program)?.parent()?;
    (!may_write(directory)).then_some(ELSEWHERE)
}

fn run(program: &str, args: &[&OsStr]) -> Result<(), String> {
    let done = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if done.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&done.stderr);
    Err(format!("{program}: {}", said.trim()))
}

/// As it is, with its signature.
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let _ = fs::remove_dir_all(to);
    run("/usr/bin/ditto", &[from.as_ref(), to.as_ref()])
}

fn beside(bundle: &Path, suffix: &str) -> PathBuf {
    let mut name = bundle.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// Puts what is at `from` in the place of `bundle`, or leaves that as it was.
fn replace(bundle: &Path, from: &Path) -> Result<(), String> {
    let (new, old) = (beside(bundle, ".new"), beside(bundle, ".old"));
    copy(from, &new)?;
    let what = |e: std::io::Error| e.to_string();
    let _ = fs::remove_dir_all(&old);
    let was_there = bundle.exists();
    if was_there {
        fs::rename(bundle, &old).map_err(what)?;
    }
    fs::rename(&new, bundle).map_err(|e| {
        if was_there {
            let _ = fs::rename(&old, bundle);
        }
        what(e)
    })
}

/// Puts the bundle in the disk image at `image` in the place of this one.
pub fn install(program: &Path, image: &Path) -> Result<(), String> {
    let bundle = bundle(program).ok_or("this viewer is not in its bundle")?;
    let name = bundle.file_name().ok_or("this viewer has no name")?;
    let volume = image.with_extension("volume");
    fs::create_dir_all(&volume).map_err(|e| e.to_string())?;
    let attach = [
        "attach",
        "-nobrowse",
        "-readonly",
        "-noautoopen",
        "-mountpoint",
    ];
    let mut args: Vec<&OsStr> = attach.iter().map(OsStr::new).collect();
    args.extend([volume.as_os_str(), image.as_os_str()]);
    run("/usr/bin/hdiutil", &args)?;
    // Whatever this one is called by now.
    let there = volume.join("Outpost Viewer.app");
    let done = if there.is_dir() {
        replace(bundle, &there)
    } else {
        Err(format!("there is no {} in it", name.display()))
    };
    let detach = [OsStr::new("detach"), OsStr::new("-force"), volume.as_ref()];
    let _ = run("/usr/bin/hdiutil", &detach);
    let _ = fs::remove_dir(volume);
    done
}

/// What is left of the version before this one.
pub fn tidy(program: &Path) {
    if let Some(bundle) = bundle(program) {
        let _ = fs::remove_dir_all(beside(bundle, ".old"));
        let _ = fs::remove_dir_all(beside(bundle, ".new"));
    }
}

/// Has macOS open links with the bundle that this is in. One that was opened in
/// its disk image is put with the other programs first.
pub fn settle(program: &Path) -> Result<Ready, String> {
    let Some(bundle) = bundle(program) else {
        return Err(
            "The viewer only opens links from inside its bundle, Outpost Viewer.app.".into(),
        );
    };
    let mut place = bundle.to_owned();
    let moved = is_passing(bundle);
    if moved {
        let all = Path::new("/Applications");
        let own = home().join("Applications");
        let into = if may_write(all) { all } else { &own };
        fs::create_dir_all(into).map_err(|e| format!("It cannot be stored: {e}."))?;
        place = into.join("Outpost Viewer.app");
        replace(&place, bundle).map_err(|e| format!("It cannot be stored: {e}."))?;
    }
    // macOS finds it sooner or later by itself.
    if let Err(e) = run(REGISTER, &[OsStr::new("-f"), place.as_ref()]) {
        tracing::warn!(error = %e, "macOS was not told of the viewer");
    }
    Ok(Ready { place, moved })
}

/// Opens every link that comes with a viewer of its own.
pub fn open_links() {
    window::on_address(|link| {
        let opened = std::env::current_exe()
            .and_then(|program| Command::new(program).args(["--link", &link]).spawn());
        match opened {
            Ok(mut viewer) => {
                OPENED.store(true, Ordering::Relaxed);
                // Somebody has to take note of its end.
                std::thread::spawn(move || viewer.wait());
            }
            Err(e) => tracing::error!(error = %e, "a link is not opened"),
        }
    });
}

/// Whether one was.
pub fn has_opened() -> bool {
    OPENED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_viewer_knows_its_bundle() {
        let there = "/Applications/Outpost Viewer.app";
        let program = format!("{there}/Contents/MacOS/outpost-viewer");
        assert_eq!(bundle(Path::new(&program)), Some(Path::new(there)));
        assert_eq!(bundle(Path::new("/usr/local/bin/outpost-viewer")), None);
        assert_eq!(bundle(Path::new("/a/b/c/outpost-viewer")), None);
        assert!(!is_passing(Path::new(there)));
        assert!(is_passing(Path::new(
            "/Volumes/Outpost Viewer/Outpost Viewer.app"
        )));
        assert!(is_passing(Path::new(
            "/private/var/folders/x/T/AppTranslocation/1/d/Outpost Viewer.app"
        )));
    }

    #[test]
    fn a_newer_bundle_takes_the_place_of_all_of_the_old_one() {
        let directory = tempfile::tempdir().unwrap();
        let at = |name: &str| directory.path().join(name);
        let make = |name: &str, file: &str| {
            fs::create_dir_all(at(name).join("Contents")).unwrap();
            fs::write(at(name).join("Contents").join(file), file).unwrap();
        };
        make("Outpost Viewer.app", "old");
        make("from", "new");
        replace(&at("Outpost Viewer.app"), &at("from")).unwrap();
        assert!(at("Outpost Viewer.app/Contents/new").exists());
        assert!(!at("Outpost Viewer.app/Contents/old").exists());
        assert!(at("Outpost Viewer.app.old").exists());
        tidy(&at("Outpost Viewer.app/Contents/MacOS/outpost-viewer"));
        assert!(!at("Outpost Viewer.app.old").exists());
        // What is not there changes nothing.
        assert!(replace(&at("Outpost Viewer.app"), &at("nothing")).is_err());
        assert!(at("Outpost Viewer.app/Contents/new").exists());
        assert!(may_write(directory.path()) && !may_write(&at("nothing")));
    }
}
