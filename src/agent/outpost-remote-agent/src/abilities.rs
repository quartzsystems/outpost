// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What the device can do in a session, as the viewer is told: the service
//! knows a part of it, and the helper the rest.

use std::sync::{Mutex, MutexGuard};

use wire::remote::{Abilities, Ability};

use crate::stage::{SERVICES, Stage};

#[derive(Default)]
pub struct Known(Mutex<Parts>);

#[derive(Default)]
struct Parts {
    service: Option<Vec<Ability>>,
    before_restart: String,
    /// As the present helper said, or the one before until it does.
    helper: Option<Abilities>,
}

impl Known {
    fn parts(&self) -> MutexGuard<'_, Parts> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Looks for the service's part, which may take a while.
    pub fn look(&self, stage: &dyn Stage) {
        let (service, before) = (service(stage), stage.before_restart());
        let mut parts = self.parts();
        parts.service = Some(service);
        parts.before_restart = before.unwrap_or_default();
    }

    pub fn helper(&self, said: Abilities) {
        self.parts().helper = Some(said);
    }

    /// All that is known; `None` before the service has looked.
    pub fn all(&self) -> Option<Abilities> {
        let parts = self.parts();
        let mut list = parts.service.clone()?;
        let mut all = parts.helper.clone().unwrap_or_default();
        list.append(&mut all.list);
        all.before_restart.clone_from(&parts.before_restart);
        Some(all.with(list))
    }
}

/// What the service knows without a session.
pub fn service(stage: &dyn Stage) -> Vec<Ability> {
    SERVICES.map(|c| Ability::new(c, stage.can(c))).into()
}

/// What is said within a sentence, as one.
#[cfg(any(windows, target_os = "macos", test))]
pub fn sentence(why: &str) -> String {
    let mut rest = why.chars();
    let first = rest.next().into_iter().flat_map(char::to_uppercase);
    let mut sentence: String = first.chain(rest).collect();
    if !sentence.is_empty() && !sentence.ends_with('.') {
        sentence.push('.');
    }
    sentence
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Arc;

    use wire::remote::Can;

    use super::*;
    use crate::{
        kit::{HELPERS, Pretend, abilities},
        stage::InProcess,
    };

    #[test]
    fn every_ability_has_one_who_knows_it() {
        let mut all: Vec<_> = SERVICES.into_iter().chain(HELPERS).collect();
        all.sort_unstable();
        assert_eq!(all, Can::ALL);
    }

    #[test]
    fn it_is_put_together() {
        let kit = Pretend::default();
        kit.held.get().cannot.push((Can::BlockInput, "No.".into()));
        let known = Known::default();
        known.helper(abilities(&kit));
        assert_eq!(known.all(), None);
        let stage = InProcess::new(Arc::new(kit));
        stage.restarts().before = Some("Somebody must be there.".into());
        known.look(&stage);
        let all = known.all().unwrap();
        assert!(all.files && all.screenshots && all.credentials);
        assert_eq!(all.unavailable(Can::BlockInput), Some("No."));
        assert_eq!(all.unavailable(Can::Restart), None);
        assert_eq!(all.before_restart, "Somebody must be there.");
    }

    #[test]
    fn a_reason_is_a_sentence() {
        assert_eq!(sentence("it is so"), "It is so.");
        assert_eq!(sentence("It is so."), "It is so.");
        assert_eq!(sentence(""), "");
    }
}
