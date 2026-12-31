// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Tells the program with the icon in the tray who is connected: both run in
//! the logon session, and neither agent knows of the other for it.

use std::thread::{self, JoinHandle};

use tokio::{sync::oneshot, time::sleep};
use wire::{EndSession, Message as _, SessionStatus, remote::Present};

/// Somebody else has the place, such as the helper before this one.
const AGAIN: std::time::Duration = std::time::Duration::from_secs(1);

/// Answers whoever comes for as long as this is there.
pub struct Meeting {
    end: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Meeting {
    /// `ended` is told when the person ends the session, where they may.
    pub fn open(present: &Present, ended: impl Fn() + Send + 'static) -> Self {
        let status = SessionStatus {
            who: present.who.clone(),
            since: present.since,
            may_end: present.may_end,
        };
        let (end, ending) = oneshot::channel();
        let thread = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(async {
                    tokio::select! {
                        () = receive(&status, &ended) => {}
                        _ = ending => {}
                    }
                }),
                Err(error) => tracing::warn!(%error, "the tray is not told who is connected"),
            }
        });
        Self {
            end: Some(end),
            thread: Some(thread),
        }
    }
}

impl Drop for Meeting {
    fn drop(&mut self) {
        drop(self.end.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn receive(status: &SessionStatus, ended: &impl Fn()) {
    let mut said = false;
    loop {
        let error = match service::meeting::Door::open() {
            Ok(mut door) => loop {
                match door.next().await {
                    // There is one tray in a session: the next one comes when
                    // this one is gone.
                    Ok((mut hear, mut say)) => {
                        if say.say(&status.encode_to_vec()).await.is_err() {
                            continue;
                        }
                        while let Ok(message) = hear.next().await {
                            if status.may_end && EndSession::decode(&*message).is_ok() {
                                ended();
                            }
                        }
                    }
                    Err(e) => break e,
                }
            },
            Err(e) => e,
        };
        if !std::mem::replace(&mut said, true) {
            tracing::warn!(%error, "the tray is not told who is connected");
        }
        sleep(AGAIN).await;
    }
}
