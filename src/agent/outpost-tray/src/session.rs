// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Who is connected to this desktop, from whoever serves them there.

use std::{io, pin::pin, thread, time::Duration};

use service::meeting::meet;
use tokio::sync::mpsc;
use wire::{EndSession, Message as _, SessionStatus};

/// How often somebody may have come.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// Has the session ended that there is.
#[derive(Clone)]
pub struct Ender(mpsc::UnboundedSender<()>);

impl Ender {
    pub fn end(&self) {
        let _ = self.0.send(());
    }
}

/// Tells who is there, whenever that changes and for as long as this runs.
pub fn follow(tell: impl Fn(Option<SessionStatus>) + Send + 'static) -> Ender {
    let (end, mut ends) = mpsc::unbounded_channel();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let Ok(runtime) = runtime else { return };
        runtime.block_on(async {
            loop {
                if one(&tell, &mut ends).await.is_ok() {
                    tell(None);
                }
                tokio::time::sleep(LOOK_EVERY).await;
            }
        });
    });
    Ender(end)
}

/// From when somebody is there until they are gone. An error: nobody was.
async fn one(
    tell: &impl Fn(Option<SessionStatus>),
    ends: &mut mpsc::UnboundedReceiver<()>,
) -> io::Result<()> {
    let (mut hear, mut say) = meet().await?;
    // What was wanted of one before is not for this one.
    while ends.try_recv().is_ok() {}
    loop {
        let mut next = pin!(hear.next());
        let said = loop {
            tokio::select! {
                said = &mut next => break said,
                Some(()) = ends.recv() => {
                    if say.say(&EndSession {}.encode_to_vec()).await.is_err() {
                        return Ok(());
                    }
                }
            }
        };
        match said.map(|bytes| SessionStatus::decode(&*bytes)) {
            Ok(Ok(status)) => tell(Some(status)),
            _ => return Ok(()),
        }
    }
}
