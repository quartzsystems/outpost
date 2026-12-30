// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! File Explorer itself is asked: which folder its windows show and what the
//! items in them are, through the interfaces it has for that. Which item is at
//! the point is known to UI Automation only, by its name and mostly its place in
//! the list; they have to agree with what Explorer says.
//!
//! What Explorer answers is worked out in Explorer, for whoever is signed in.
//! Nothing here may turn an item into a path by itself: this process belongs
//! to the system, whose desktop is another one.

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        Storage::FileSystem::GetDriveTypeW,
        System::{
            Com::{
                CLSCTX_ENABLE_CLOAKING, CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER,
                COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
                CoUninitialize, IDispatch, IServiceProvider,
            },
            SystemServices::{SFGAO_FILESYSTEM, SFGAO_FOLDER, SFGAO_STREAM},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
                UIA_DataItemControlTypeId, UIA_ListItemControlTypeId,
            },
            Shell::{
                Common::{ITEMIDLIST, STRRET},
                IFolderView, IShellBrowser, IShellFolder, IShellWindows, IWebBrowser2,
                PathCreateFromUrlW, SHGDN_FORPARSING, SHGDN_NORMAL, SHGDNF, SID_STopLevelBrowser,
                SVGIO_ALLVIEW, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows, StrRetToBufW,
            },
            WindowsAndMessaging::{
                GA_ROOT, GetAncestor, GetClassNameW, IsChild, IsWindowVisible, WindowFromPoint,
            },
        },
    },
    core::{Interface, PWSTR, Result},
};

use super::Below;

const ANSWERS_WITHIN_MS: u32 = 700;
/// The item at a point is this far above what is pointed at: its icon, its
/// name or one of its columns.
const ABOVE: usize = 4;
/// In a folder with more items than these none is looked for by its name: there
/// is not the time.
const SEARCHED: i32 = 1000;
/// Of a drive on the network, which only the person signed in has.
const DRIVE_REMOTE: u32 = 4;

type Said<T> = std::result::Result<T, String>;

/// COM, for as long as this thread needs it. Explorer does not tell a thread of
/// the other kind which window a view has.
struct Com;

impl Com {
    fn new() -> Result<Self> {
        // SAFETY: takes no pointers; undone once by dropping, on this thread,
        // after all that was made meanwhile.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: once for the one time it was begun.
        unsafe { CoUninitialize() };
    }
}

pub fn below(x: i32, y: i32) -> Said<Below> {
    service::desktop::follow().map_err(|e| e.to_string())?;
    let _com = Com::new().map_err(|e| e.to_string())?;
    look(POINT { x, y }).map_err(|e| e.to_string())
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 64];
    // SAFETY: the buffer is live and says how large it is; a window that is
    // gone has no name.
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0)])
}

/// Said each time: nobody else could find out why. Never which folder it was.
fn nowhere(why: &str) -> Below {
    tracing::info!(why, "a drop goes nowhere");
    Below::Nowhere
}

fn look(at: POINT) -> Result<Below> {
    // SAFETY: windows are only numbers to these.
    let (window, top) = unsafe {
        let window = WindowFromPoint(at);
        (window, GetAncestor(window, GA_ROOT))
    };
    let desktop = match class_of(top).as_str() {
        "Progman" | "WorkerW" => true,
        "CabinetWClass" => false,
        other => {
            return Ok(nowhere(&format!("it is a window of the class {other}")));
        }
    };
    // Its folders have places of their own, beside the folder that is shown.
    if !desktop && class_of(window) == "SysTreeView32" {
        return Ok(nowhere("it is the tree beside a folder"));
    }
    let windows = explorers()?;
    let Some(view) = (if desktop {
        Some(View::of(&desktop_of(&windows)?)?)
    } else {
        shown_in(&windows, top)?
    }) else {
        return Ok(nowhere("Explorer does not say what its window shows"));
    };
    let Some(folder) = view.folder(desktop)? else {
        return Ok(nowhere("what is shown is no folder on a drive"));
    };
    let in_list = window == view.window || {
        // SAFETY: as above.
        unsafe { IsChild(view.window, window) }.as_bool()
    };
    let item = if in_list {
        match item_at(at)? {
            Some(pointed) => match view.item(&pointed)? {
                Some(item) => view.path_of(&item)?,
                // There is one, but which is not known.
                None => return Ok(nowhere("it is not certain which item it is")),
            },
            None => None,
        }
    } else {
        None
    };
    Ok(match item {
        Some(path) => Below::Folder(path),
        None if desktop => Below::Desktop(folder),
        None => Below::Folder(folder),
    })
}

/// The windows of Explorer. It has them for whoever it runs as and nobody else,
/// so the system asks as that person; from then on Explorer answers it as well.
fn explorers() -> Result<IShellWindows> {
    let ask = |how| {
        // SAFETY: a class with the interface that is asked for.
        unsafe { CoCreateInstance(&ShellWindows, None, how) }
    };
    service::os::as_user(|| ask(CLSCTX_LOCAL_SERVER | CLSCTX_ENABLE_CLOAKING))
        .unwrap_or_else(|| ask(CLSCTX_LOCAL_SERVER))
}

fn desktop_of(windows: &IShellWindows) -> Result<IDispatch> {
    let (none, mut window) = (VARIANT::default(), 0);
    // SAFETY: pointers to live variables.
    unsafe {
        windows.FindWindowSW(
            &raw const none,
            &raw const none,
            SWC_DESKTOP,
            &raw mut window,
            SWFO_NEEDDISPATCH,
        )
    }
}

/// What this window of Explorer shows: with tabs, the one in front.
fn shown_in(windows: &IShellWindows, top: HWND) -> Result<Option<View>> {
    // SAFETY: calls of an interface that is live, with live arguments.
    unsafe {
        for i in 0..windows.Count()? {
            // One that closes meanwhile is not the one that is meant.
            let Ok(one) = windows.Item(&VARIANT::from(i)) else {
                continue;
            };
            let Ok(view) = View::of(&one) else { continue };
            if GetAncestor(view.window, GA_ROOT) == top && IsWindowVisible(view.window).as_bool() {
                return Ok(Some(view));
            }
        }
    }
    Ok(None)
}

/// What a window or the desktop shows.
struct View {
    browser: IDispatch,
    view: IFolderView,
    items: IShellFolder,
    window: HWND,
}

/// The number of an item in its folder.
struct Item(*mut ITEMIDLIST);

impl Drop for Item {
    fn drop(&mut self) {
        // SAFETY: it was given to us to be freed, which this does once.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

impl View {
    fn of(browser: &IDispatch) -> Result<Self> {
        // SAFETY: calls of interfaces that are live, with live arguments.
        unsafe {
            let services: IServiceProvider = browser.cast()?;
            let shell: IShellBrowser = services.QueryService(&SID_STopLevelBrowser)?;
            let shown = shell.QueryActiveShellView()?;
            let view: IFolderView = shown.cast()?;
            Ok(Self {
                browser: browser.clone(),
                items: view.GetFolder()?,
                window: shown.GetWindow()?,
                view,
            })
        }
    }

    /// The folder that is shown, if it is a real one that can be reached.
    fn folder(&self, desktop: bool) -> Result<Option<PathBuf>> {
        if desktop {
            // No number at all is the folder itself.
            let itself = ITEMIDLIST::default();
            return Ok(real(self.name(&raw const itself, SHGDN_FORPARSING)?));
        }
        // SAFETY: calls of interfaces that are live, with live arguments; the
        // buffer is as long as is said.
        unsafe {
            let url = self.browser.cast::<IWebBrowser2>()?.LocationURL()?;
            if !url.to_string().to_ascii_lowercase().starts_with("file:") {
                return Ok(None);
            }
            let mut path = [0u16; 2084];
            let mut length = 2084;
            PathCreateFromUrlW(&url, PWSTR(path.as_mut_ptr()), &raw mut length, 0)?;
            let path = &path[..usize::try_from(length).unwrap_or(0).min(path.len())];
            Ok(real(String::from_utf16_lossy(path)))
        }
    }

    fn name(&self, item: *const ITEMIDLIST, how: SHGDNF) -> Result<String> {
        let mut said = STRRET::default();
        let mut name = [0u16; 2084];
        // SAFETY: the item is one of this folder's and live, and so is what is
        // written to; the name is freed by the second of these.
        unsafe {
            self.items.GetDisplayNameOf(item, how, &raw mut said)?;
            StrRetToBufW(&raw mut said, Some(item), &mut name)?;
        }
        let length = name.iter().position(|c| *c == 0).unwrap_or(0);
        Ok(String::from_utf16_lossy(&name[..length]))
    }

    /// The item that is pointed at, if it is certain which one that is: the one
    /// at its place, if that has its name, or the only one of that name.
    fn item(&self, pointed: &Pointed) -> Result<Option<Item>> {
        // SAFETY: a call of an interface that is live.
        let count = unsafe { self.view.ItemCount(SVGIO_ALLVIEW) }?;
        if let Some(place) = pointed.place.filter(|p| (0..count).contains(p)) {
            let item = self.at_place(place)?;
            if self.name(item.0, SHGDN_NORMAL)? == pointed.name {
                return Ok(Some(item));
            }
        }
        let mut found = None;
        for place in 0..count.min(SEARCHED) {
            let item = self.at_place(place)?;
            if self.name(item.0, SHGDN_NORMAL)? != pointed.name {
                continue;
            }
            if found.is_some() {
                tracing::debug!("two items have the name of what is there");
                return Ok(None);
            }
            found = Some(item);
        }
        if found.is_none() || count > SEARCHED {
            let has_place = pointed.place.is_some();
            tracing::debug!(count, has_place, "it is not certain which item is there");
            return Ok(None);
        }
        Ok(found)
    }

    fn at_place(&self, place: i32) -> Result<Item> {
        // SAFETY: a call of an interface that is live.
        unsafe { self.view.Item(place) }.map(Item)
    }

    /// Where an item is, if it is a real folder.
    fn path_of(&self, item: &Item) -> Result<Option<PathBuf>> {
        let wanted = SFGAO_FOLDER.0 | SFGAO_FILESYSTEM.0;
        // An archive is a folder and a file.
        let mut has = wanted | SFGAO_STREAM.0;
        // SAFETY: the item is one of this folder's and live, and so is the
        // number that is written to.
        unsafe {
            self.items
                .GetAttributesOf(&[item.0.cast_const()], &raw mut has)?;
        }
        if has & (wanted | SFGAO_STREAM.0) != wanted {
            return Ok(None);
        }
        Ok(real(self.name(item.0, SHGDN_FORPARSING)?))
    }
}

/// A folder that is there, on a drive of this computer.
fn real(path: String) -> Option<PathBuf> {
    let drive = path.get(..3).filter(|d| d.ends_with(":\\"))?;
    let drive: Vec<u16> = drive.encode_utf16().chain([0]).collect();
    // SAFETY: a live text that ends with a 0.
    let kind = unsafe { GetDriveTypeW(windows::core::PCWSTR(drive.as_ptr())) };
    (kind != DRIVE_REMOTE && Path::new(&path).is_dir()).then(|| path.into())
}

/// An item, as UI Automation knows it.
struct Pointed {
    place: Option<i32>,
    name: String,
}

/// The item of a list at this point; `None` between them.
fn item_at(at: POINT) -> Result<Option<Pointed>> {
    // SAFETY: a class with the interface that is asked for, and calls of
    // interfaces that are live.
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        if let Ok(patient) = automation.cast::<IUIAutomation2>() {
            patient.SetConnectionTimeout(ANSWERS_WITHIN_MS)?;
            patient.SetTransactionTimeout(ANSWERS_WITHIN_MS)?;
        }
        let up = automation.ControlViewWalker()?;
        let mut element: IUIAutomationElement = automation.ElementFromPoint(at)?;
        for _ in 0..ABOVE {
            let kind = element.CurrentControlType()?;
            if kind == UIA_ListItemControlTypeId || kind == UIA_DataItemControlTypeId {
                let id = element.CurrentAutomationId()?.to_string();
                return Ok(Some(Pointed {
                    place: place_in(&id),
                    name: element.CurrentName()?.to_string(),
                }));
            }
            let Ok(above) = up.GetParentElement(&element) else {
                break;
            };
            element = above;
        }
        Ok(None)
    }
}

/// `7` and `ListViewItem-7` are both the eighth.
fn place_in(id: &str) -> Option<i32> {
    let number = id.rsplit('-').next()?;
    number.parse().ok()
}
