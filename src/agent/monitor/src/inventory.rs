// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The inventory, sent only when the server has another one.

use std::time::Duration;

use tokio::time::Instant;
use wire::{Hardware, InventoryHash, InventoryPart, Lease, MAX_PART_BYTES, Message, Software};

/// While connected it is looked at this often.
pub const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
/// A connection that comes and goes does not have it looked at each time.
const FRESH: Duration = Duration::from_secs(10 * 60);

/// An inventory as it is sent.
pub struct Inventory {
    sha256: Vec<u8>,
    leases: Vec<Lease>,
    parts: Vec<InventoryPart>,
    taken: Instant,
}

impl Inventory {
    pub fn new(hardware: Hardware, software: Vec<Software>) -> Self {
        // A lease that was renewed makes it no other inventory.
        let lasting = Hardware {
            leases: Vec::new(),
            ..hardware.clone()
        };
        let sha256 = signing::sha256(
            &InventoryPart {
                hardware: Some(lasting),
                software: software.clone(),
                ..InventoryPart::default()
            }
            .encode_to_vec(),
        )
        .to_vec();
        Self {
            leases: hardware.leases.clone(),
            parts: parts(&sha256, hardware, software),
            sha256,
            taken: Instant::now(),
        }
    }

    pub fn is_fresh(&self) -> bool {
        self.taken.elapsed() < FRESH
    }

    pub fn hash(&self) -> InventoryHash {
        InventoryHash {
            sha256: self.sha256.clone(),
            leases: self.leases.clone(),
        }
    }

    pub fn parts(&self) -> &[InventoryPart] {
        &self.parts
    }
}

fn parts(sha256: &[u8], hardware: Hardware, software: Vec<Software>) -> Vec<InventoryPart> {
    let new = |index: usize, hardware| InventoryPart {
        sha256: sha256.to_vec(),
        index: u32::try_from(index).unwrap_or(u32::MAX),
        last: false,
        hardware,
        software: Vec::new(),
    };
    let mut parts = Vec::new();
    let mut part = new(0, Some(hardware));
    let mut bytes = part.encoded_len();
    for program in software {
        // Its tag and length, too.
        let more = program.encoded_len() + 6;
        if bytes + more > MAX_PART_BYTES && !(part.software.is_empty() && part.index > 0) {
            parts.push(part);
            part = new(parts.len(), None);
            bytes = part.encoded_len();
        }
        bytes += more;
        part.software.push(program);
    }
    part.last = true;
    parts.push(part);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inventory_is_sent_in_small_parts() {
        let software: Vec<_> = (0..5000)
            .map(|n| Software {
                name: format!("package-{n}"),
                version: "1.2.3".into(),
                publisher: "Somebody".into(),
                installed_on: "2026-01-01".into(),
            })
            .collect();
        let inventory = Inventory::new(Hardware::default(), software.clone());
        let parts = inventory.parts();
        assert!(parts.len() > 2);
        assert!(parts.iter().all(|p| p.encoded_len() <= MAX_PART_BYTES));
        assert!(parts.iter().enumerate().all(|(i, p)| {
            p.index as usize == i
                && p.last == (i + 1 == parts.len())
                && (i == 0) == p.hardware.is_some()
        }));
        let all: Vec<_> = parts.iter().flat_map(|p| p.software.clone()).collect();
        assert_eq!(all, software);

        // Another hash as soon as anything differs.
        let other = Inventory::new(Hardware::default(), software[1..].to_vec());
        assert_ne!(other.hash(), inventory.hash());
        // But for a lease, which comes along with the same one.
        let leases = vec![Lease {
            adapter: "eth0".into(),
            obtained: 1,
            expires: 2,
        }];
        let hardware = Hardware {
            leases: leases.clone(),
            ..Hardware::default()
        };
        let renewed = Inventory::new(hardware, software);
        assert_eq!(renewed.hash().sha256, inventory.hash().sha256);
        assert_eq!(renewed.hash().leases, leases);
        let empty = Inventory::new(Hardware::default(), Vec::new());
        assert!(empty.parts().len() == 1 && empty.parts()[0].last);
    }
}
