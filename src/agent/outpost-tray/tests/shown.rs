// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The program as outpost-agent starts it, in a real taskbar on Windows, and
//! with a desktop's side of a tray that is made up on Linux.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    process::{Child, ChildStdout, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use wire::{Communicator, TrayLink, TrayNews, TrayState, pipe};

struct Tray {
    child: Child,
    news: mpsc::Receiver<TrayNews>,
}

fn state(name: &str) -> TrayState {
    TrayState {
        shows: Some(Communicator {
            version: 1,
            tray: true,
            name: name.into(),
            about: true,
            host_name: "PC-1".into(),
            links: vec![TrayLink {
                label: "Portal".into(),
                url: "https://help.example.com/a?b=c&d=e".into(),
            }],
            session_status: true,
            ..Communicator::default()
        }),
        agent_version: "1.2.3".into(),
        connected: true,
    }
}

impl Tray {
    fn start(command: &mut Command) -> Self {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut from: ChildStdout = child.stdout.take().unwrap();
        let (tell, news) = mpsc::channel();
        thread::spawn(move || {
            while let Ok(n) = pipe::read::<TrayNews>(&mut from) {
                let _ = tell.send(n);
            }
        });
        Self { child, news }
    }

    fn say(&mut self, state: &TrayState) {
        pipe::write(self.child.stdin.as_mut().unwrap(), state).unwrap();
    }

    fn next(&self, limit: u64) -> TrayNews {
        self.news.recv_timeout(Duration::from_secs(limit)).unwrap()
    }

    /// It ends by itself, soon.
    fn end(mut self) {
        drop(self.child.stdin.take());
        for _ in 0..100 {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success());
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("it did not end with its input");
    }
}

fn program() -> Command {
    Command::new(env!("CARGO_BIN_EXE_outpost-tray"))
}

#[cfg(windows)]
#[test]
fn the_taskbar_has_the_icon_until_its_input_ends() {
    let mut tray = Tray::start(&mut program());
    tray.say(&state("Outpost's test"));
    let news = tray.next(90);
    assert!(news.is_shown, "{}", news.problem);
    tray.say(&state("Another name"));
    thread::sleep(Duration::from_millis(300));
    assert!(tray.child.try_wait().unwrap().is_none());
    tray.end();
}

#[cfg(target_os = "linux")]
mod desktop {
    use std::{collections::HashMap, fs, io::BufRead as _, os::unix::fs::PermissionsExt as _};

    use wire::{EndSession, Message as _, SessionStatus};
    use zbus::{Connection, OwnedVariant, block_on, interface};

    use super::*;

    struct Bus(Child, String);

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// `None` where there is no program for it.
    fn bus() -> Option<Bus> {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .ok()?;
        let mut address = String::new();
        std::io::BufReader::new(child.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        Some(Bus(child, address.trim().into()))
    }

    struct Watcher(mpsc::Sender<String>);

    #[interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, service: &str) {
            self.0.send(service.into()).unwrap();
        }

        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            true
        }
    }

    type Layout = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);

    fn call<B, R>(bus: &Connection, to: &str, path: &str, of: &str, name: &str, body: &B) -> R
    where
        B: serde::Serialize + zbus::DynamicType,
        R: serde::de::DeserializeOwned + zbus::Type,
    {
        let answer = block_on(bus.call_method(Some(to), path, Some(of), name, body)).unwrap();
        answer.body().deserialize().unwrap()
    }

    /// The labels of the menu, with their numbers.
    fn menu(bus: &Connection, to: &str) -> Vec<(i32, String)> {
        let (_, (_, _, children)): (u32, Layout) = call(
            bus,
            to,
            "/Menu",
            "com.canonical.dbusmenu",
            "GetLayout",
            &(0i32, -1i32, Vec::<String>::new()),
        );
        let of = |child: OwnedVariant| {
            let child = zbus::Structure::try_from(child).unwrap();
            let (id, mut properties, _): Layout = child.try_into().unwrap();
            let label = properties.remove("label");
            (
                id,
                label
                    .map(|l| String::try_from(l).unwrap())
                    .unwrap_or_default(),
            )
        };
        children.into_iter().map(of).collect()
    }

    fn choose(bus: &Connection, to: &str, label: &str) {
        let menu = menu(bus, to);
        let (id, _) = menu.iter().find(|(_, l)| l == label).unwrap();
        let body = (*id, "clicked", zbus::Variant::from(0i32), 0u32);
        let _: () = call(bus, to, "/Menu", "com.canonical.dbusmenu", "Event", &body);
    }

    #[test]
    fn a_desktop_is_given_the_icon_once_it_has_a_tray() {
        let Some(daemon) = bus() else {
            println!("skipped: there is no dbus-daemon");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let opened = dir.path().join("opened");
        let opener = dir.path().join("xdg-open");
        let script = format!("#!/bin/sh\nprintf %s \"$1\" > {}\n", opened.display());
        fs::write(&opener, script).unwrap();
        fs::set_permissions(&opener, fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let mut tray = Tray::start(
            program()
                .env("DBUS_SESSION_BUS_ADDRESS", &daemon.1)
                .env("XDG_RUNTIME_DIR", dir.path())
                .env("PATH", path),
        );
        tray.say(&state("Acme_Help"));
        let news = tray.next(20);
        assert!(
            !news.is_shown && news.problem.contains("no tray"),
            "{news:?}"
        );

        let (tell, registered) = mpsc::channel();
        let desktop = zbus::connection::Builder::address(daemon.1.as_str())
            .serve_at("/StatusNotifierWatcher", Watcher(tell))
            .name("org.kde.StatusNotifierWatcher")
            .build();
        let desktop = block_on(desktop).unwrap();
        let item = registered.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(tray.next(20).is_shown);
        let title: OwnedVariant = call(
            &desktop,
            &item,
            "/StatusNotifierItem",
            "org.freedesktop.DBus.Properties",
            "Get",
            &("org.kde.StatusNotifierItem", "Title"),
        );
        assert_eq!(String::try_from(title).unwrap(), "Acme_Help");
        let labels: Vec<String> = menu(&desktop, &item).into_iter().map(|(_, l)| l).collect();
        assert_eq!(labels[0], "Acme__Help");
        assert!(labels.contains(&"    Device name: PC-1".into()));
        assert!(labels.contains(&"    Nobody is connected".into()));

        choose(&desktop, &item, "Portal");
        for _ in 0..100 {
            if opened.exists() && !fs::read(&opened).unwrap().is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let address = fs::read_to_string(&opened).unwrap();
        assert_eq!(address, "https://help.example.com/a?b=c&d=e");

        // Somebody connects, is ended by the person, and is gone.
        let door = dir.path().join("outpost-session.sock");
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let mut door = service::meeting::Door::open_at(&door).unwrap();
            let (mut hear, mut say) = door.next().await.unwrap();
            let status = SessionStatus {
                who: "Alex Example".into(),
                since: 1_700_000_000,
                may_end: true,
            };
            say.say(&status.encode_to_vec()).await.unwrap();
            let has = |text: &str| {
                let menu = menu(&desktop, &item);
                menu.iter().any(|(_, l)| l.contains(text))
            };
            while !has("Alex Example is connected since 2023-11-1") {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            choose(&desktop, &item, "End Session");
            EndSession::decode(&*hear.next().await.unwrap()).unwrap();
            drop((hear, say, door));
            while !has("Nobody is connected") {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        tray.end();
    }
}
