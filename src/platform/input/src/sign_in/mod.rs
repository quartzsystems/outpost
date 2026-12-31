// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Typing a user name and a password where the screen asks for them: the
//! sign-in and lock screens, requests for permission, and what else does.
//!
//! Each of them goes where it belongs: the lock screen asks only for the
//! password of whoever is there, others for a name as well. What is on the
//! screen is known by the names Windows has for its parts, the same as for
//! people who cannot see it ([`Prompts`]). A password is only typed into a
//! place that hides it, except where nothing can be known about a program.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

use std::{
    sync::{Arc, Mutex, MutexGuard},
    thread::sleep,
    time::{Duration, Instant},
};

use crate::{Act, Error, Hands, Recorder};

/// What the screen asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    /// A password, and maybe a name with it.
    Asks {
        name: bool,
        /// It is Windows' own screen, which may be covered by its clock.
        at_sign_in: bool,
    },
    /// The sign-in screen, which shows no place for a password yet.
    Covered,
    /// For a yes or a no, which keys would answer.
    Permission,
    /// The program in front does not say.
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Password,
}

/// Knows what is asked for on the screen.
pub trait Prompts {
    fn look(&mut self) -> Result<Prompt, Error>;
    /// Has what is typed go there from now on. Fails unless it does.
    fn focus(&mut self, field: Field) -> Result<(), Error>;
    /// What is in the place for the name, if the program says such things. Fails
    /// if it would, but does not answer.
    fn name(&mut self) -> Result<Option<String>, Error>;
}

/// The screen of this process's session.
pub fn open() -> Box<dyn Prompts> {
    #[cfg(windows)]
    return Box::new(windows::Screen::new());
    #[cfg(target_os = "linux")]
    return Box::new(linux::Screen);
    #[cfg(target_os = "macos")]
    Box::new(macos::Screen::default())
}

/// The screen may take this long to show where a password goes.
const SHOWS_WITHIN: Duration = Duration::from_secs(5);
const LOOK_EVERY: Duration = Duration::from_millis(200);
/// So many characters at a time, this often: see the helper's own typing.
const AT_ONCE: usize = 16;
/// What was typed is there within this time, or went somewhere else. A busy
/// computer can take seconds to get to it.
const ARRIVES_WITHIN: Duration = Duration::from_secs(5);
/// So often the name is typed: a click that the program takes only after the
/// place for the name was chosen has it go nowhere.
const NAME_TIMES: usize = 2;
/// Written in another way than it was typed, it is all there once it has stayed
/// the same for so long.
const SETTLES: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(10);

const SPACE: u16 = 0x39;
const SHIFT: u16 = 0x2a;
const HOME: u16 = 0x47;
const END: u16 = 0x4f;

fn press(hands: &mut Hands, code: u16, extended: bool, down: bool) -> Result<(), Error> {
    hands.act(Act::Key {
        code,
        extended,
        down,
    })
}

/// Whatever is there is replaced by what is typed next.
fn mark_all(hands: &mut Hands) -> Result<(), Error> {
    for (code, extended, down) in [
        (END, true, true),
        (END, true, false),
        (SHIFT, false, true),
        (HOME, true, true),
        (HOME, true, false),
        (SHIFT, false, false),
    ] {
        press(hands, code, extended, down)?;
    }
    Ok(())
}

fn type_all(hands: &mut Hands, text: &str) -> Result<(), Error> {
    for (i, c) in text.chars().enumerate() {
        if i % AT_ONCE == AT_ONCE - 1 {
            sleep(PAUSE);
        }
        hands.act(Act::Type(c))?;
    }
    sleep(PAUSE);
    Ok(())
}

/// Waits until the name is where it belongs, and says whether it is. A program
/// takes what is typed only when it gets to it, and the focus moves at once: until
/// the name is there, the password could still go to where it can be read. What
/// was there `before` may not be known; what a program does not answer is no
/// sign that the name has arrived.
fn arrived(prompts: &mut dyn Prompts, name: &str, before: Option<&str>) -> bool {
    let since = Instant::now();
    let (mut last, mut changed) = (before.map(str::to_owned), since);
    while since.elapsed() < ARRIVES_WITHIN {
        match prompts.name() {
            // Nobody can know about this one.
            Ok(None) => return true,
            Ok(Some(now)) if now.to_lowercase().contains(&name.to_lowercase()) => return true,
            Ok(Some(now)) if last.as_ref() != Some(&now) => {
                (last, changed) = (Some(now), Instant::now());
            }
            // Some write it in another way. Only its beginning is no other way:
            // the rest went somewhere else.
            Ok(Some(now)) => {
                let is_cut = name.to_lowercase().starts_with(&now.to_lowercase());
                let is_other = !is_cut && before.is_some() && before != Some(now.as_str());
                if is_other && changed.elapsed() > SETTLES {
                    return true;
                }
            }
            Err(_) => {}
        }
        sleep(PAUSE);
    }
    false
}

/// Types the name where it belongs; fails unless it gets there.
fn type_name(hands: &mut Hands, prompts: &mut dyn Prompts, name: &str) -> Result<(), Error> {
    let before = prompts.name().ok().flatten();
    for time in 0..NAME_TIMES {
        if time > 0 {
            prompts.focus(Field::Name)?;
        }
        mark_all(hands)?;
        type_all(hands, name)?;
        if arrived(prompts, name, before.as_deref()) {
            return Ok(());
        }
    }
    Err(Error("the name did not go where it belongs".into()))
}

/// Types the name, if there is a place for it, then the password, then Enter.
pub fn sign_in(
    hands: &mut Hands,
    prompts: &mut dyn Prompts,
    name: &str,
    password: &str,
) -> Result<(), Error> {
    hands.release();
    let since = Instant::now();
    let mut lifted = false;
    loop {
        // What cannot be looked at is as good as unknown.
        match prompts.look().unwrap_or(Prompt::Unknown) {
            Prompt::Asks {
                name: has_name,
                at_sign_in,
            } => {
                let first = if has_name {
                    Field::Name
                } else {
                    Field::Password
                };
                match prompts.focus(first) {
                    Ok(()) if has_name => {
                        type_name(hands, prompts, name)?;
                        prompts.focus(Field::Password)?;
                    }
                    Ok(()) => {}
                    Err(_) if at_sign_in && since.elapsed() < SHOWS_WITHIN => {
                        lift(hands, &mut lifted)?;
                        continue;
                    }
                    Err(e) => return Err(e),
                }
                mark_all(hands)?;
                type_all(hands, password)?;
                return hands.act(Act::Type('\n'));
            }
            Prompt::Covered if since.elapsed() < SHOWS_WITHIN => lift(hands, &mut lifted)?,
            Prompt::Covered => {
                return Err(Error("the sign-in screen asks for no password".into()));
            }
            Prompt::Permission => {
                return Err(Error(
                    "what is on the screen asks for a yes or a no, and not for a password".into(),
                ));
            }
            Prompt::Unknown => {
                type_all(hands, name)?;
                type_all(hands, "\t")?;
                type_all(hands, password)?;
                return hands.act(Act::Type('\n'));
            }
        }
    }
}

/// Takes the clock off the sign-in screen, once, and waits a little.
fn lift(hands: &mut Hands, lifted: &mut bool) -> Result<(), Error> {
    if !std::mem::replace(lifted, true) {
        press(hands, SPACE, false, true)?;
        press(hands, SPACE, false, false)?;
    }
    sleep(LOOK_EVERY);
    Ok(())
}

/// A screen that is not there, for tests.
#[derive(Debug, Clone)]
pub struct Pretend {
    /// What is written down there is what is typed here.
    pub input: Recorder,
    pub asks: Arc<Mutex<Asks>>,
}

#[derive(Debug, Default)]
pub struct Asks {
    /// What it asks for, one after the other; the last one stays.
    pub prompts: Vec<Prompt>,
    /// What had the focus from which act on.
    pub focused: Vec<(Field, usize)>,
    /// What is in the place for the name, whatever is typed.
    pub name: Option<String>,
}

impl Pretend {
    pub fn asks(&self) -> MutexGuard<'_, Asks> {
        self.asks.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Prompts for Pretend {
    fn look(&mut self) -> Result<Prompt, Error> {
        let mut asks = self.asks();
        Ok(match asks.prompts.len() {
            0 => Prompt::Unknown,
            1 => asks.prompts[0],
            _ => asks.prompts.remove(0),
        })
    }

    fn focus(&mut self, field: Field) -> Result<(), Error> {
        let at = self.input.acts().len();
        self.asks().focused.push((field, at));
        Ok(())
    }

    fn name(&mut self) -> Result<Option<String>, Error> {
        Ok(self.asks().name.clone())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn typed(acts: &[Act]) -> String {
        let typed = acts.iter().filter_map(|a| match a {
            Act::Type(c) => Some(*c),
            _ => None,
        });
        typed.collect()
    }

    /// What was typed where.
    type Typed = Vec<(Option<Field>, String)>;

    fn after(prompts: &[Prompt]) -> (Result<(), Error>, Typed) {
        with_name(prompts, None)
    }

    fn with_name(prompts: &[Prompt], name: Option<&str>) -> (Result<(), Error>, Typed) {
        let input = Recorder::default();
        let mut screen = Pretend {
            input: input.clone(),
            asks: Arc::default(),
        };
        screen.asks().prompts = prompts.to_vec();
        screen.asks().name = name.map(Into::into);
        let mut hands = Hands::new(Box::new(input.clone()));
        let done = sign_in(&mut hands, &mut screen, "HOME\\anna", "pass word");
        let acts = input.acts();
        let focused = &screen.asks().focused;
        let mut all = Vec::new();
        let first = focused.first().map_or(acts.len(), |(_, at)| *at);
        if first > 0 {
            all.push((None, typed(&acts[..first])));
        }
        for (i, (field, at)) in focused.iter().enumerate() {
            let to = focused.get(i + 1).map_or(acts.len(), |(_, at)| *at);
            all.push((Some(*field), typed(&acts[*at..to])));
        }
        (done, all)
    }

    #[test]
    fn no_password_is_typed_where_the_name_did_not_arrive() {
        let asks = [Prompt::Asks {
            name: true,
            at_sign_in: false,
        }];
        let (done, typed) = with_name(&asks, Some("somebody else"));
        assert!(done.is_err());
        // It is tried again, and that is all.
        let name = (Some(Field::Name), "HOME\\anna".to_owned());
        assert_eq!(typed, [name.clone(), name]);
        let (done, typed) = with_name(&asks, Some("home\\Anna"));
        assert_eq!((done, typed.len()), (Ok(()), 2));
    }

    /// Shows these in the place for the name, each from so many milliseconds on; an
    /// empty one is no answer.
    struct Slow(Instant, &'static [(u64, &'static str)]);

    impl Prompts for Slow {
        fn look(&mut self) -> Result<Prompt, Error> {
            Ok(Prompt::Unknown)
        }

        fn focus(&mut self, _: Field) -> Result<(), Error> {
            Ok(())
        }

        fn name(&mut self) -> Result<Option<String>, Error> {
            let gone = self.0.elapsed();
            let is_shown = |(from, _): &&(u64, &str)| gone >= Duration::from_millis(*from);
            let shown = self.1.iter().rev().find(is_shown);
            match shown {
                Some((_, "")) | None => Err(Error("no answer".into())),
                Some((_, name)) => Ok(Some((*name).to_owned())),
            }
        }
    }

    #[test]
    fn a_slow_program_gets_the_whole_name_before_the_password() {
        type Shown = &'static [(u64, &'static str)];
        const OLD: Option<&str> = Some("old");
        // What was there, what is shown when, and whether the name is there after
        // at least so many milliseconds.
        let cases: [(Option<&str>, Shown, Option<u128>); 7] = [
            // Later than a name written in another way is waited for.
            (OLD, &[(0, "old"), (2500, "HOME\\anna")], Some(2500)),
            // Half of it is not all of it.
            (
                OLD,
                &[
                    (0, "old"),
                    (100, "HOM"),
                    (1800, "HOME\\an"),
                    (3000, "HOME\\anna"),
                ],
                Some(3000),
            ),
            // Nor is it when no more of it comes.
            (OLD, &[(0, "old"), (100, "H")], None),
            (OLD, &[(0, "old"), (100, "anna@home")], Some(2000)),
            (OLD, &[(0, ""), (500, "HOME\\anna")], Some(500)),
            // No answer is not a yes, nor is what may have been there all along.
            (OLD, &[(0, "")], None),
            (None, &[(0, "old")], None),
        ];
        std::thread::scope(|all| {
            for (before, shown, expected) in cases {
                all.spawn(move || {
                    let since = Instant::now();
                    let done = arrived(&mut Slow(since, shown), "HOME\\anna", before);
                    let after = since.elapsed().as_millis();
                    assert_eq!(done, expected.is_some(), "{shown:?}");
                    assert!(after >= expected.unwrap_or(0), "{shown:?} after {after}");
                });
            }
        });
    }

    #[test]
    fn each_goes_where_it_is_asked_for() {
        let asks = |name, at_sign_in| Prompt::Asks { name, at_sign_in };
        let both = vec![
            (Some(Field::Name), "HOME\\anna".to_owned()),
            (Some(Field::Password), "pass word\n".into()),
        ];
        assert_eq!(after(&[asks(true, false)]), (Ok(()), both));
        let password = (Some(Field::Password), "pass word\n".to_owned());
        assert_eq!(
            after(&[asks(false, true)]),
            (Ok(()), vec![password.clone()])
        );
        // A key is pressed first, and nothing typed.
        let covered = after(&[Prompt::Covered, Prompt::Covered, asks(false, true)]);
        assert_eq!(covered, (Ok(()), vec![(None, String::new()), password]));
        let blind = "HOME\\anna\tpass word\n".to_owned();
        assert_eq!(after(&[Prompt::Unknown]), (Ok(()), vec![(None, blind)]));
        let (done, all) = after(&[Prompt::Permission]);
        assert!(done.is_err() && all.is_empty(), "{all:?}");
    }
}
