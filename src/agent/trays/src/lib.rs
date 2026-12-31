// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Keeps `outpost-tray` running in every desktop where somebody is signed in,
//! for as long as there is to be an icon, and tells it what to show.
//!
//! The program runs with the person's rights and no others, and is spoken with
//! through its standard input and output only. Whatever it says may have been
//! made up by that person: all that is taken from it is why it has no icon.

mod desktops;
mod program;

use std::{
    collections::HashMap,
    io::{self, Read, Write},
    sync::{Arc, mpsc as threads},
    thread,
    time::{Duration, Instant},
};

use tokio::{
    sync::{mpsc, watch},
    task::spawn_blocking,
    time::{MissedTickBehavior, interval},
};
use wire::{TrayNews, TrayState, pipe};

#[cfg(target_os = "linux")]
pub use desktops::relay;
pub use desktops::system;
pub use program::program;

/// How often the desktops are looked at.
const LOOK_EVERY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 3000 });
/// Started again after this long when it ended by itself, then after twice as
/// long, up to the second.
const AGAIN: Duration = Duration::from_millis(if cfg!(test) { 40 } else { 5000 });
const AGAIN_AT_MOST: Duration = Duration::from_secs(300);
/// One that ran for this long is started again soon.
const RAN_WELL: Duration = Duration::from_secs(600);
/// To take its icon away before it is killed: Windows leaves it there else.
const TO_END: Duration = Duration::from_secs(1);
const MOST_PROBLEM_CHARS: usize = 200;

/// A program that was started in a desktop.
pub struct Tray {
    pub to: Box<dyn Write + Send>,
    pub from: Box<dyn Read + Send>,
    /// Ends it when dropped, if it still runs.
    pub guard: Box<dyn Send>,
}

/// Where people are signed in.
pub trait Desktops: Send + Sync {
    /// The desktops there are, by any number that stays the same.
    fn signed_in(&self) -> Vec<u32>;
    fn start(&self, desktop: u32) -> io::Result<Tray>;
}

/// What a tray said, `None` at its end.
struct Said {
    desktop: u32,
    serial: u64,
    news: Option<TrayNews>,
}

struct Running {
    serial: u64,
    since: Instant,
    news: TrayNews,
    /// `None` once it is to end.
    tell: Option<threads::Sender<Arc<TrayState>>>,
    /// Says nothing: closed when the program has ended.
    ended: threads::Receiver<()>,
    guard: Option<Box<dyn Send>>,
}

impl Running {
    fn new(desktop: u32, serial: u64, tray: Tray, said: mpsc::Sender<Said>) -> io::Result<Self> {
        let Tray {
            mut to,
            mut from,
            guard,
        } = tray;
        let (tell, told) = threads::channel::<Arc<TrayState>>();
        let small = || thread::Builder::new().stack_size(128 << 10);
        // Threads, since one that hangs must hold up nobody else.
        small().name("tray-to".into()).spawn(move || {
            while let Ok(state) = told.recv() {
                if pipe::write(&mut to, &*state).is_err() {
                    return;
                }
            }
        })?;
        let (ends, ended) = threads::channel::<()>();
        small().name("tray-from".into()).spawn(move || {
            let tell = |news| {
                said.blocking_send(Said {
                    desktop,
                    serial,
                    news,
                })
            };
            while let Ok(news) = pipe::read::<TrayNews>(&mut from) {
                if tell(Some(news)).is_err() {
                    break;
                }
            }
            drop(ends);
            let _ = tell(None);
        })?;
        Ok(Self {
            serial,
            since: Instant::now(),
            news: TrayNews::default(),
            tell: Some(tell),
            ended,
            guard: Some(guard),
        })
    }

    fn tell(&self, state: &Arc<TrayState>) {
        if let Some(tell) = &self.tell {
            let _ = tell.send(state.clone());
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // The end of its input, and with it its own.
        self.tell = None;
        let _ = self.ended.recv_timeout(TO_END);
        self.guard = None;
    }
}

/// When a desktop's is started again.
#[derive(Clone, Copy)]
struct Again {
    at: Instant,
    wait: Duration,
}

/// Does all of it until the state's sender is gone. `problem` is why no icon
/// is there where one should be.
pub async fn keep(
    desktops: Arc<dyn Desktops>,
    mut state: watch::Receiver<TrayState>,
    problem: watch::Sender<String>,
) {
    let (said, mut hears) = mpsc::channel::<Said>(16);
    let mut running: HashMap<u32, Running> = HashMap::new();
    let mut again: HashMap<u32, Again> = HashMap::new();
    let mut serial = 0;
    let mut look = interval(LOOK_EVERY);
    look.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        let now = Arc::new(state.borrow_and_update().clone());
        let is_wanted = now.shows.as_ref().is_some_and(|s| s.tray);
        if is_wanted {
            for one in running.values() {
                one.tell(&now);
            }
        } else {
            running.clear();
            again.clear();
        }
        // Until the state changes.
        loop {
            tokio::select! {
                changed = state.changed() => match changed {
                    Ok(()) => break,
                    Err(_) => return,
                },
                Some(s) = hears.recv() => {
                    let Some(one) = running.get_mut(&s.desktop).filter(|r| r.serial == s.serial)
                    else {
                        continue;
                    };
                    match s.news {
                        Some(news) => one.news = news,
                        None => {
                            let before = again.get(&s.desktop).map(|a| a.wait);
                            let wait = match before {
                                Some(before) if one.since.elapsed() < RAN_WELL => {
                                    (before * 2).min(AGAIN_AT_MOST)
                                }
                                _ => AGAIN,
                            };
                            again.insert(s.desktop, Again { at: Instant::now() + wait, wait });
                            running.remove(&s.desktop);
                        }
                    }
                }
                _ = look.tick(), if is_wanted => {
                    let all = desktops.clone();
                    let there = spawn_blocking(move || all.signed_in()).await.unwrap_or_default();
                    running.retain(|d, _| there.contains(d));
                    again.retain(|d, _| there.contains(d));
                    for desktop in there {
                        let is_early = again.get(&desktop).is_some_and(|a| Instant::now() < a.at);
                        if is_early || running.contains_key(&desktop) {
                            continue;
                        }
                        serial += 1;
                        let (all, said) = (desktops.clone(), said.clone());
                        let started = spawn_blocking(move || {
                            Running::new(desktop, serial, all.start(desktop)?, said)
                        })
                        .await
                        .unwrap_or_else(|e| Err(io::Error::other(e)));
                        match started {
                            Ok(one) => {
                                one.tell(&now);
                                running.insert(desktop, one);
                            }
                            Err(error) => {
                                let wait = again.get(&desktop).map_or(AGAIN, |a| a.wait * 2);
                                let wait = wait.min(AGAIN_AT_MOST);
                                tracing::warn!(%error, desktop, "the tray does not start");
                                again.insert(desktop, Again { at: Instant::now() + wait, wait });
                            }
                        }
                    }
                }
            }
            tell_problem(&running, &problem);
        }
        tell_problem(&running, &problem);
    }
}

fn tell_problem(running: &HashMap<u32, Running>, to: &watch::Sender<String>) {
    let mut found = String::new();
    if !running.values().any(|r| r.news.is_shown) {
        let first = running.values().find(|r| !r.news.problem.is_empty());
        let text = first.map(|r| r.news.problem.as_str()).unwrap_or_default();
        found = text
            .chars()
            .filter(|c| !c.is_control())
            .take(MOST_PROBLEM_CHARS)
            .collect();
    }
    to.send_if_modified(|p| {
        let changed = *p != found;
        *p = found;
        changed
    });
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    use wire::Communicator;

    use super::*;

    /// Desktops whose trays are threads that write down what they are told.
    #[derive(Default)]
    struct Pretend {
        there: Mutex<Vec<u32>>,
        told: Arc<Mutex<Vec<(u32, String)>>>,
        alive: Arc<AtomicUsize>,
        started: AtomicUsize,
        /// What each says at first.
        says: Mutex<TrayNews>,
        /// They end at once.
        breaks: bool,
    }

    impl Desktops for Pretend {
        fn signed_in(&self) -> Vec<u32> {
            self.there.lock().unwrap().clone()
        }

        fn start(&self, desktop: u32) -> io::Result<Tray> {
            let (mut theirs, to) = io::pipe()?;
            let (from, mut output) = io::pipe()?;
            let (told, alive) = (self.told.clone(), self.alive.clone());
            let (says, breaks) = (self.says.lock().unwrap().clone(), self.breaks);
            self.started.fetch_add(1, Ordering::SeqCst);
            thread::spawn(move || {
                alive.fetch_add(1, Ordering::SeqCst);
                pipe::write(&mut output, &says).unwrap();
                while !breaks && let Ok(state) = pipe::read::<TrayState>(&mut theirs) {
                    let name = state.shows.unwrap().name;
                    told.lock().unwrap().push((desktop, name));
                }
                alive.fetch_sub(1, Ordering::SeqCst);
            });
            Ok(Tray {
                to: Box::new(to),
                from: Box::new(from),
                guard: Box::new(()),
            })
        }
    }

    fn shows(tray: bool, name: &str) -> TrayState {
        TrayState {
            shows: Some(Communicator {
                tray,
                name: name.into(),
                ..Communicator::default()
            }),
            ..TrayState::default()
        }
    }

    async fn until(what: impl Fn() -> bool) {
        for _ in 0..500 {
            if what() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("it did not happen");
    }

    #[tokio::test]
    async fn every_desktop_has_one_while_the_policy_says_so() {
        let all = Arc::new(Pretend::default());
        *all.there.lock().unwrap() = vec![1, 2];
        let state = watch::Sender::new(shows(false, "none"));
        let problem = watch::Sender::new(String::new());
        tokio::spawn(keep(all.clone(), state.subscribe(), problem.clone()));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(all.started.load(Ordering::SeqCst), 0);

        state.send_replace(shows(true, "a"));
        until(|| all.told.lock().unwrap().len() == 2).await;
        // Who signs in gets one, too, and one that signs out loses it.
        all.there.lock().unwrap().push(3);
        until(|| all.told.lock().unwrap().contains(&(3, "a".into()))).await;
        all.there.lock().unwrap().remove(0);
        until(|| all.alive.load(Ordering::SeqCst) == 2).await;
        state.send_replace(shows(true, "b"));
        until(|| {
            let told = all.told.lock().unwrap();
            [2, 3].iter().all(|d| told.contains(&(*d, "b".into())))
        })
        .await;
        assert_eq!(all.started.load(Ordering::SeqCst), 3);

        state.send_replace(shows(false, "b"));
        until(|| all.alive.load(Ordering::SeqCst) == 0).await;
        state.send_replace(shows(true, "c"));
        until(|| all.alive.load(Ordering::SeqCst) == 2).await;
        // With whoever says what they show, they end.
        drop(state);
        until(|| all.alive.load(Ordering::SeqCst) == 0).await;
    }

    #[tokio::test]
    async fn one_that_ends_is_started_again_later_and_later() {
        let all = Arc::new(Pretend {
            breaks: true,
            ..Pretend::default()
        });
        *all.there.lock().unwrap() = vec![1];
        let state = watch::Sender::new(shows(true, "a"));
        let task = keep(
            all.clone(),
            state.subscribe(),
            watch::Sender::new(String::new()),
        );
        let _ = tokio::time::timeout(Duration::from_millis(700), task).await;
        // At 0, 40, 120, 280 and 600 ms, about.
        let started = all.started.load(Ordering::SeqCst);
        assert!((2..=5).contains(&started), "{started}");
    }

    #[tokio::test]
    async fn why_there_is_no_icon_is_known_unless_there_is_one() {
        let all = Arc::new(Pretend::default());
        *all.says.lock().unwrap() = TrayNews {
            is_shown: false,
            problem: format!("No tray.\n{}", "x".repeat(500)),
        };
        *all.there.lock().unwrap() = vec![1];
        let state = watch::Sender::new(shows(true, "a"));
        let problem = watch::Sender::new(String::new());
        tokio::spawn(keep(all.clone(), state.subscribe(), problem.clone()));
        until(|| problem.borrow().starts_with("No tray.x")).await;
        assert_eq!(problem.borrow().chars().count(), MOST_PROBLEM_CHARS);
        *all.says.lock().unwrap() = TrayNews {
            is_shown: true,
            problem: String::new(),
        };
        all.there.lock().unwrap().push(2);
        until(|| problem.borrow().is_empty()).await;
    }
}
