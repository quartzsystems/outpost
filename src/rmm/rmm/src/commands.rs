// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Which command key devices trust, and the commands they refuse.

use http::agents::Peer;
use model::AgentKind;
use wire::command_refused;

use crate::{Rmm, deliver::Deliver, metrics::clean_to};

impl Rmm {
    /// A device said which key it takes commands from. If that is not the
    /// present one it is sent that, on the word of the one it has.
    pub(crate) async fn command_key_trusted(
        &self,
        peer: Peer,
        trusted: &[u8],
    ) -> Result<(), db::Error> {
        let present = self.command_keys.public().to_bytes();
        if *trusted == present {
            db::command_keys::trusted(&self.pool, peer.device, trusted).await?;
            // Now it takes what waits for it.
            let _ = self.deliveries.send(Deliver::Device(peer.device));
            self.tell_watched(peer.device);
            self.send_uninstalls(&[peer.device]).await?;
            self.send_update_policies(&[peer.device], true).await?;
            return Ok(());
        }
        let expires_at = peer.until(wire::COMMAND_GOOD_FOR);
        let signature = if trusted.is_empty() {
            Vec::new()
        } else {
            let device = peer.device.to_string();
            let Some(signature) = self.command_keys.introduce(trusted, &device, expires_at) else {
                tracing::warn!(
                    device = %peer.device,
                    "a device takes commands from a key this instance does not have; \
                     install its agent again"
                );
                return Ok(());
            };
            // Kept for as long as this device needs it.
            db::command_keys::trusted(&self.pool, peer.device, trusted).await?;
            signature.to_vec()
        };
        self.agents.say(
            peer.device,
            AgentKind::Rmm,
            wire::CommandKey {
                public_key: present.to_vec(),
                expires_at,
                signature,
            },
        );
        Ok(())
    }

    /// Records what a device refused to do, and ends what was waiting for it.
    pub(crate) async fn command_refused(
        &self,
        peer: Peer,
        refused: &wire::CommandRefused,
    ) -> Result<(), db::Error> {
        http::agents::record_command_refused(&self.pool, peer, refused).await?;
        if refused.purpose() == command_refused::Purpose::Job
            && let Ok(run) = refused.id.parse()
        {
            self.run_refused(peer, run, &refused.reason).await?;
        }
        if refused.purpose() == command_refused::Purpose::Uninstall
            && let Ok(id) = refused.id.parse()
        {
            let reason = format!("the device refused it: {}", clean_to(&refused.reason, 500));
            self.uninstall_failed(peer.device, id, &reason).await?;
        }
        if refused.purpose() == command_refused::Purpose::Terminal
            && let Ok(id) = refused.id.parse()
        {
            let reason = clean_to(&refused.reason, 300);
            self.terminals.refused(peer.device, id, &reason);
        }
        Ok(())
    }
}
