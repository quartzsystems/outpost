// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Being a service on systems that ask with SIGTERM.

use tokio::{
    signal::unix::{SignalKind, signal},
    sync::watch,
};

use crate::{Error, Service};

pub fn is_administrator() -> bool {
    rustix::process::geteuid().is_root()
}

pub fn run<F>(_: Service, work: impl FnOnce(watch::Receiver<bool>) -> F) -> Result<u8, Error>
where
    F: Future<Output = u8>,
{
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let code = runtime.block_on(async {
        let (stop, stopped) = watch::channel(false);
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        tokio::spawn(async move {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
            stop.send_replace(true);
            // Kept, so that the work does not see a channel without a sender.
            std::future::pending::<()>().await;
        });
        Ok::<_, Error>(work(stopped).await)
    })?;
    runtime.shutdown_background();
    Ok(code)
}
