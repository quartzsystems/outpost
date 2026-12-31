// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Whether a session may begin: what the signed order says of asking whoever
//! is at the device, and what they answered. Nothing of the device goes out
//! and nothing comes in before that is settled, whatever a viewer or the
//! server says.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::{sync::watch, time::Instant};
use wire::remote::{
    AtDevice, Permission, Present, Question, ToldAtDevice, at_device::Ask, permission::Answer,
    told_at_device::What,
};

/// Whatever the order says, nobody is given less or more time.
const WAIT: std::ops::RangeInclusive<u32> = 10..=120;
/// Nobody presses a button before they can have read what it is about: what
/// was meant for something else at that place.
const TOO_SOON: Duration = Duration::from_millis(400);
/// A logon session that is not to be shown is not the console's any more after
/// so long.
const LEAVES_WITHIN: Duration = Duration::from_secs(5);

/// Why a session is over, for the server's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over {
    pub reason: String,
    pub by_person: bool,
}

/// Who is at a logon session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    /// Empty: nobody is signed in.
    pub name: String,
    pub is_locked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stand {
    /// It may be shown.
    Open,
    /// Somebody is asked.
    Asks,
    /// They do not want this logon session to be shown: another one is.
    Elsewhere,
    /// It is not shown for now: they have just said so.
    Closed,
    /// The session ends.
    Over,
}

struct Asked {
    session: u32,
    person: String,
    at: Instant,
    until: Instant,
    answer: Option<bool>,
}

#[derive(Default)]
struct Inner {
    /// These logon sessions may be shown.
    allowed: BTreeSet<u32>,
    asked: Option<Asked>,
    /// Nobody allowed this one, and when that was.
    refused: Option<(u32, Instant)>,
}

pub struct Consent {
    says: AtDevice,
    who: String,
    inner: Mutex<Inner>,
    /// Whether the session has begun: once it has, it goes on.
    begun: watch::Sender<bool>,
    /// Whether somebody is being asked now.
    asks: watch::Sender<bool>,
    /// What the server is told of it, the latest.
    permission: watch::Sender<Option<Permission>>,
    over: watch::Sender<Option<Over>>,
    since: Mutex<Option<i64>>,
    /// Whether people were told that somebody is connected.
    noticed: AtomicBool,
    /// Where it is noted that this session was allowed, for after a restart.
    note: PathBuf,
    id: String,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Consent {
    /// `says` is `None` from an older server: nobody is asked or told.
    pub fn new(
        says: Option<AtDevice>,
        user_name: &str,
        id: &str,
        restarts: u32,
        state: &Path,
    ) -> Self {
        let says = says.unwrap_or(AtDevice {
            ask: Ask::Never.into(),
            show_who: true,
            ..AtDevice::default()
        });
        let who = match user_name.trim() {
            name if says.show_who && !name.is_empty() => name,
            _ => "A technician",
        };
        let note = state.join("allowed-session");
        // Only the server's order says that there was a restart, but only this
        // device whether the session was allowed before it.
        let goes_on = restarts > 0 && fs::read_to_string(&note).is_ok_and(|n| n == id);
        Self {
            who: who.to_owned(),
            says,
            inner: Mutex::default(),
            begun: watch::Sender::new(goes_on),
            asks: watch::Sender::new(false),
            permission: watch::Sender::new(None),
            over: watch::Sender::new(None),
            since: Mutex::new(goes_on.then(now)),
            noticed: AtomicBool::new(goes_on),
            note,
            id: id.to_owned(),
        }
    }

    pub fn who(&self) -> &str {
        &self.who
    }

    pub fn has_begun(&self) -> bool {
        *self.begun.borrow()
    }

    /// Whether what a helper shows and does is for the viewer now.
    pub fn is_open(&self) -> bool {
        self.has_begun() && !*self.asks.borrow()
    }

    pub fn begins(&self) -> watch::Receiver<bool> {
        self.begun.subscribe()
    }

    pub fn asking(&self) -> watch::Receiver<bool> {
        self.asks.subscribe()
    }

    pub fn permission(&self) -> watch::Receiver<Option<Permission>> {
        self.permission.subscribe()
    }

    pub fn is_over(&self) -> watch::Receiver<Option<Over>> {
        self.over.subscribe()
    }

    /// Whether it matters who is there now, see [`Self::stand`].
    pub fn wonders(&self, session: u32) -> bool {
        let inner = lock(&self.inner);
        inner.asked.is_none() && !inner.allowed.contains(&session)
    }

    /// How it stands with showing this logon session, which the technician
    /// `chose` or the device has at its console.
    pub fn stand(&self, session: u32, chose: bool, person: impl FnOnce() -> Person) -> Stand {
        if self.over.borrow().is_some() {
            return Stand::Over;
        }
        let mut inner = lock(&self.inner);
        if inner.asked.is_none() {
            if inner.allowed.contains(&session) {
                return Stand::Open;
            }
            // One that is left on its way out is still the console's.
            if let Some((refused, at)) = inner.refused
                && refused == session
                && !chose
                && at.elapsed() < LEAVES_WITHIN
            {
                return Stand::Closed;
            }
            // Once it has begun it follows the console, but somebody else's
            // logon session is not taken without asking.
            if self.has_begun() && !chose && inner.refused.is_none_or(|r| r.0 != session) {
                inner.allowed.insert(session);
                return Stand::Open;
            }
            let person = person();
            let asks = match self.says.ask() {
                Ask::Never => false,
                Ask::SignedIn => !person.name.is_empty() && !person.is_locked,
                // Also what this agent does not know.
                Ask::Always | Ask::Unspecified => true,
            };
            if !asks {
                return self.allow(&mut inner, session);
            }
            let wait = self.says.wait_seconds.clamp(*WAIT.start(), *WAIT.end());
            let at = Instant::now();
            tracing::info!(session, "whoever is at the device is asked");
            self.tell(Answer::Unspecified, &person.name, false);
            inner.asked = Some(Asked {
                session,
                person: person.name,
                at,
                until: at + Duration::from_secs(wait.into()),
                answer: None,
            });
            self.asks.send_replace(true);
            return Stand::Asks;
        }
        let Some(asked) = &mut inner.asked else {
            return Stand::Asks;
        };
        // The console may have changed hands meanwhile: whoever is there now
        // has the time that is left.
        asked.session = session;
        let (answer, allowed) = match asked.answer {
            Some(true) => (Answer::Allowed, true),
            Some(false) => (Answer::Denied, false),
            None if Instant::now() >= asked.until => {
                (Answer::Unanswered, self.says.allow_unanswered)
            }
            None => return Stand::Asks,
        };
        let name = std::mem::take(&mut asked.person);
        inner.asked = None;
        tracing::info!(session, ?answer, allowed, "that is settled");
        self.tell(answer, &name, allowed);
        if allowed {
            return self.allow(&mut inner, session);
        }
        if self.has_begun() {
            inner.refused = Some((session, Instant::now()));
            self.asks.send_replace(false);
            return Stand::Elsewhere;
        }
        let reason = match answer {
            Answer::Denied => "The person at the device said no",
            _ => "Nobody at the device answered",
        };
        self.over.send_replace(Some(Over {
            reason: reason.into(),
            by_person: false,
        }));
        Stand::Over
    }

    fn allow(&self, inner: &mut Inner, session: u32) -> Stand {
        inner.allowed.insert(session);
        if !self.has_begun() {
            if let Err(error) = link::write_private(&self.note, self.id.as_bytes()) {
                tracing::warn!(%error, "after a restart it is asked again");
            }
            lock(&self.since).get_or_insert_with(now);
        }
        self.asks.send_replace(false);
        self.begun.send_replace(true);
        Stand::Open
    }

    /// The session is over, and does not go on after a restart.
    pub fn forget(&self) {
        if self.has_begun()
            && let Err(error) = fs::remove_file(&self.note)
        {
            tracing::debug!(%error, "it was not noted that the session was allowed");
        }
    }

    fn tell(&self, answer: Answer, person: &str, allowed: bool) {
        self.permission.send_replace(Some(Permission {
            answer: answer.into(),
            person: person.to_owned(),
            allowed,
        }));
    }

    /// Somebody at the device pressed one of the question's buttons.
    pub fn answered(&self, allowed: bool) {
        if let Some(asked) = &mut lock(&self.inner).asked
            && asked.at.elapsed() >= TOO_SOON
        {
            asked.answer.get_or_insert(allowed);
        }
    }

    /// Or the one that ends the session.
    pub fn ended(&self) {
        if self.says.may_end && self.has_begun() {
            self.over.send_if_modified(|over| {
                let first = over.is_none();
                over.get_or_insert_with(|| Over {
                    reason: "The person at the device ended the session".into(),
                    by_person: true,
                });
                first
            });
        }
    }

    /// What a helper is to ask now.
    pub fn question(&self) -> Option<ToldAtDevice> {
        let inner = lock(&self.inner);
        let asked = inner.asked.as_ref()?;
        let left = asked.until.saturating_duration_since(Instant::now());
        Some(told(What::Question(Question {
            title: self.support().to_owned(),
            who: self.who.clone(),
            message: self.says.message.clone(),
            milliseconds: u32::try_from(left.as_millis()).unwrap_or(0),
            allow_unanswered: self.says.allow_unanswered,
        })))
    }

    fn support(&self) -> &str {
        match self.says.support.trim() {
            "" => "Outpost",
            name => name,
        }
    }

    /// What a helper is to show while the session goes on.
    pub fn present(&self) -> ToldAtDevice {
        told(What::Present(Present {
            who: self.who.clone(),
            since: lock(&self.since).unwrap_or_else(now),
            banner: self.says.banner,
            may_end: self.says.may_end,
        }))
    }

    /// Said once, when it begins.
    pub fn first_notice(&self) -> Option<ToldAtDevice> {
        let text = format!("{} is connected to this device.", self.who);
        let first = !self.noticed.swap(true, Ordering::Relaxed);
        (self.says.notify_start && first).then(|| told(What::Notice(text)))
    }

    /// Said after it has ended.
    pub fn last_notice(&self) -> Option<ToldAtDevice> {
        let text = format!("{} is not connected any more.", self.who);
        let said = self.says.notify_end && self.has_begun();
        said.then(|| told(What::Notice(text)))
    }
}

fn told(what: What) -> ToldAtDevice {
    ToldAtDevice { what: Some(what) }
}

fn now() -> i64 {
    link::clock_ms() / 1000
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn says(ask: Ask) -> AtDevice {
        AtDevice {
            ask: ask.into(),
            wait_seconds: 30,
            support: "Acme Help".into(),
            may_end: true,
            ..AtDevice::default()
        }
    }

    fn anna() -> Person {
        Person {
            name: "anna".into(),
            is_locked: false,
        }
    }

    fn locked() -> Person {
        Person {
            is_locked: true,
            ..anna()
        }
    }

    const LONG: Duration = Duration::from_secs(31);

    #[tokio::test(start_paused = true)]
    async fn who_is_asked_follows_from_the_setting_and_who_is_there() {
        let state = tempfile::tempdir().unwrap();
        for (ask, person, asks) in [
            (Ask::Never, anna(), false),
            (Ask::SignedIn, anna(), true),
            (Ask::SignedIn, locked(), false),
            (Ask::SignedIn, Person::default(), false),
            (Ask::Always, anna(), true),
            (Ask::Always, locked(), true),
            (Ask::Always, Person::default(), true),
            // From a newer server.
            (Ask::Unspecified, Person::default(), true),
        ] {
            let c = Consent::new(Some(says(ask)), "Alex", "1", 0, state.path());
            assert!(!c.has_begun() && !c.is_open());
            let stand = c.stand(1, false, || person.clone());
            assert_eq!(stand == Stand::Asks, asks, "{ask:?} {person:?}");
            assert_eq!(c.is_open(), !asks);
            assert_eq!(c.question().is_some(), asks);
        }
        // An older server says nothing of it.
        let c = Consent::new(None, "Alex", "1", 0, state.path());
        assert_eq!(c.stand(1, false, anna), Stand::Open);
        assert_eq!((c.first_notice(), c.last_notice()), (None, None));
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_counts_and_none_is_as_the_policy_has_it() {
        let state = tempfile::tempdir().unwrap();
        for (answer, unanswered, allowed) in [
            (Some(true), false, true),
            (Some(false), true, false),
            (None, false, false),
            (None, true, true),
        ] {
            let says = AtDevice {
                allow_unanswered: unanswered,
                ..says(Ask::Always)
            };
            let c = Consent::new(Some(says), "Alex", "1", 0, state.path());
            assert_eq!(c.stand(1, false, anna), Stand::Asks);
            // Pressed by whoever was just about to press something else.
            c.answered(true);
            assert_eq!(c.stand(1, false, anna), Stand::Asks);
            tokio::time::advance(TOO_SOON).await;
            match answer {
                Some(answer) => {
                    c.answered(answer);
                    // The first one counts.
                    c.answered(!answer);
                }
                None => tokio::time::advance(LONG).await,
            }
            let stand = c.stand(1, false, anna);
            assert_eq!(stand, if allowed { Stand::Open } else { Stand::Over });
            assert_eq!((c.is_open(), c.has_begun()), (allowed, allowed));
            let said = c.permission().borrow().clone().unwrap();
            assert_eq!((said.allowed, &*said.person), (allowed, "anna"));
            assert_eq!(said.answer() == Answer::Unanswered, answer.is_none());
            assert_eq!(c.is_over().borrow().is_some(), !allowed);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn anothers_logon_session_is_asked_for_by_itself() {
        let state = tempfile::tempdir().unwrap();
        let c = Consent::new(Some(says(Ask::SignedIn)), "Alex", "1", 0, state.path());
        assert_eq!(c.stand(1, false, Person::default), Stand::Open);
        // The technician signs in there, and the console becomes another one.
        assert_eq!(c.stand(1, false, anna), Stand::Open);
        assert_eq!(c.stand(2, false, anna), Stand::Open);
        assert_eq!(c.stand(3, true, anna), Stand::Asks);
        assert!(c.has_begun() && !c.is_open());
        tokio::time::advance(LONG).await;
        assert_eq!(c.stand(3, true, anna), Stand::Elsewhere);
        assert!(c.is_open() && c.is_over().borrow().is_none());
        // Nor is it shown because the console is still there.
        assert_eq!(c.stand(3, false, anna), Stand::Closed);
        assert_eq!(c.stand(2, false, anna), Stand::Open);
        tokio::time::advance(LEAVES_WITHIN).await;
        assert_eq!(c.stand(3, false, anna), Stand::Asks);
    }

    #[tokio::test(start_paused = true)]
    async fn what_was_allowed_stays_so_over_a_restart_and_nothing_else() {
        let state = tempfile::tempdir().unwrap();
        let new = |id, restarts| {
            Consent::new(Some(says(Ask::Always)), "Alex", id, restarts, state.path())
        };
        assert!(!new("a", 1).has_begun(), "it never was");
        let c = new("a", 0);
        assert_eq!(c.stand(1, false, anna), Stand::Asks);
        tokio::time::advance(TOO_SOON).await;
        c.answered(true);
        assert_eq!(c.stand(1, false, anna), Stand::Open);
        assert!(new("a", 1).has_begun());
        assert!(!new("a", 0).has_begun());
        assert!(!new("b", 1).has_begun());
        c.forget();
        assert!(!new("a", 1).has_begun(), "it is over");
    }

    #[tokio::test]
    async fn only_who_may_ends_it() {
        let state = tempfile::tempdir().unwrap();
        for may_end in [false, true] {
            let says = AtDevice {
                may_end,
                ..says(Ask::Never)
            };
            let c = Consent::new(Some(says), "Alex", "1", 0, state.path());
            c.ended();
            assert_eq!(*c.is_over().borrow(), None, "it has not begun");
            c.stand(1, false, anna);
            c.ended();
            let over = c.is_over().borrow().clone();
            assert_eq!(over.is_some_and(|o| o.by_person), may_end);
        }
        // Nor does anybody learn a name that is not to be shown.
        let c = Consent::new(Some(says(Ask::Never)), "Alex", "1", 0, state.path());
        assert_eq!(c.who(), "A technician");
    }
}
