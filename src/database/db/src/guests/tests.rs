// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(clippy::unwrap_used)]

use model::{GuestKind, GuestState, SiteId};
use sqlx::PgPool;

use super::*;
use crate::{
    enrollment::tests::{enroll, facts, site},
    inventory::{Adapter, Hardware, Sections},
};

const A: &str = "00112233-4455-6677-8899-aabbccddeeff";
/// The same with its first three parts turned around.
const A_TURNED: &str = "33221100-5544-7766-8899-AABBCCDDEEFF";
const B: &str = "11111111-2222-3333-4444-555555555555";

fn mac(n: u8) -> String {
    format!("bc:24:11:00:00:{n:02x}")
}

fn guest(id: &str, uuid: &str, macs: &[u8]) -> Guest {
    Guest {
        kind: GuestKind::VirtualMachine,
        id: id.into(),
        name: format!("vm-{id}"),
        state: GuestState::Running,
        state_word: String::new(),
        processors: 2,
        memory_bytes: 1 << 31,
        memory_used_bytes: None,
        storage_bytes: 1 << 35,
        started_at: OffsetDateTime::from_unix_timestamp(1_790_000_000).ok(),
        os: "Debian".into(),
        uuid_key: model::uuid_key(uuid),
        mac_addresses: macs.iter().copied().map(mac).collect(),
    }
}

struct Bed {
    conn: sqlx::pool::PoolConnection<sqlx::Postgres>,
    company: CompanyId,
    site: SiteId,
    devices: u8,
}

impl Bed {
    async fn new(pool: &PgPool) -> Self {
        let mut conn = pool.acquire().await.unwrap();
        let (company, site) = site(&mut conn, "Acme", "HQ").await;
        Self {
            conn,
            company,
            site,
            devices: 0,
        }
    }

    async fn device(&mut self, uuid: &str, macs: &[u8]) -> DeviceId {
        self.devices += 1;
        let n = self.devices;
        let name = facts(&format!("device-{n}"));
        let id = enroll(&mut self.conn, self.company, self.site, n, &name).await;
        self.hardware(id, uuid, macs).await;
        id
    }

    async fn hardware(&mut self, device: DeviceId, uuid: &str, macs: &[u8]) {
        let adapter = |n: &u8| Adapter {
            name: format!("eth{n}"),
            hardware_address: mac(*n).to_uppercase(),
            ip_addresses: Vec::new(),
            subnets: Vec::new(),
            gateways: Vec::new(),
            dhcp_enabled: None,
            dhcp_server: String::new(),
        };
        let h = Hardware {
            system_uuid: uuid.into(),
            adapters: macs.iter().map(adapter).collect(),
            ..Hardware::default()
        };
        crate::inventory::replace(
            &mut self.conn,
            device,
            &[1; 32],
            &h,
            &Sections::default(),
            &[],
        )
        .await
        .unwrap();
    }

    async fn has(&mut self, host: DeviceId, guests: &[Guest]) {
        replace(&mut self.conn, host, guests).await.unwrap();
    }

    /// What the guests of `host` are, by name, once that is worked out.
    async fn matches(&mut self, host: DeviceId) -> Vec<Option<DeviceId>> {
        assert!(take_work(&mut *self.conn).await.unwrap(), "nothing to do");
        rematch(&mut self.conn).await.unwrap();
        assert!(rematch(&mut self.conn).await.unwrap().is_empty(), "stable");
        self.known(host).await
    }

    async fn known(&mut self, host: DeviceId) -> Vec<Option<DeviceId>> {
        let (guests, _) = list(&mut self.conn, host).await.unwrap();
        guests.into_iter().map(|(_, device)| device).collect()
    }

    async fn host_of(&mut self, device: DeviceId) -> Option<DeviceId> {
        let host = host_of(&mut *self.conn, device).await.unwrap();
        host.map(|h| h.id)
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_uuid_matches_in_either_byte_order(pool: PgPool) {
    let mut bed = Bed::new(&pool).await;
    let host = bed.device(B, &[200]).await;
    let one = bed.device(A_TURNED, &[]).await;
    bed.has(host, &[guest("1", A, &[]), guest("2", "", &[])])
        .await;
    assert_eq!(bed.matches(host).await, [Some(one), None]);
    assert_eq!(bed.host_of(one).await, Some(host));
    assert_eq!(bed.host_of(host).await, None);
    // It gets another one, and is nobody's any more.
    bed.hardware(one, "", &[]).await;
    assert_eq!(bed.matches(host).await, [None, None]);
    assert_eq!(bed.host_of(one).await, None);
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_hardware_address_matches_only_one_device(pool: PgPool) {
    let mut bed = Bed::new(&pool).await;
    let host = bed.device("", &[200]).await;
    let one = bed.device("", &[1, 2]).await;
    let list = [guest("1", A, &[2, 9]), guest("2", "", &[200])];
    bed.has(host, &list).await;
    // The second has its host's address, which does not make it its host.
    assert_eq!(bed.matches(host).await, [Some(one), None]);
    // Another device with the address: it could be either.
    let two = bed.device("", &[2]).await;
    assert_eq!(bed.matches(host).await, [None, None]);
    // The UUID decides.
    bed.hardware(two, A, &[2]).await;
    assert_eq!(bed.matches(host).await, [Some(two), None]);
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_copy_and_its_original_match_nobody(pool: PgPool) {
    let mut bed = Bed::new(&pool).await;
    let host = bed.device("", &[200]).await;
    let original = bed.device(A, &[1]).await;
    bed.has(host, &[guest("1", A, &[1])]).await;
    assert_eq!(bed.matches(host).await, [Some(original)]);
    // Not by the hardware address either.
    let copy = bed.device(A_TURNED, &[2]).await;
    assert_eq!(bed.matches(host).await, [None]);
    // Archiving the copy puts it right, and so does another UUID.
    crate::devices::archive(&mut *bed.conn, copy, None)
        .await
        .unwrap();
    assert_eq!(bed.matches(host).await, [Some(original)]);
    let other = bed.device(A, &[3]).await;
    assert_eq!(bed.matches(host).await, [None]);
    bed.hardware(other, B, &[3]).await;
    assert_eq!(bed.matches(host).await, [Some(original)]);
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_guest_that_moves_is_with_its_new_host(pool: PgPool) {
    let mut bed = Bed::new(&pool).await;
    let old = bed.device("", &[200]).await;
    let new = bed.device("", &[201]).await;
    let one = bed.device(A, &[1]).await;
    let moving = guest("1", A, &[1]);
    bed.has(old, std::slice::from_ref(&moving)).await;
    assert_eq!(bed.matches(old).await, [Some(one)]);
    // Both have it for a moment, and the old one says so once more.
    bed.has(new, std::slice::from_ref(&moving)).await;
    assert_eq!(bed.matches(new).await, [Some(one)]);
    bed.has(old, std::slice::from_ref(&moving)).await;
    assert_eq!(bed.matches(old).await, [None]);
    assert_eq!(bed.host_of(one).await, Some(new));
    bed.has(old, &[]).await;
    assert_eq!(bed.matches(new).await, [Some(one)]);
    // It stays with the one where it runs, as with a replica.
    let mut replica = moving.clone();
    replica.state = GuestState::Stopped;
    bed.has(old, &[replica]).await;
    assert_eq!(bed.matches(new).await, [Some(one)]);
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn archived_devices_are_no_matches(pool: PgPool) {
    let mut bed = Bed::new(&pool).await;
    let host = bed.device("", &[200]).await;
    let one = bed.device(A, &[1]).await;
    let two = bed.device(B, &[2]).await;
    bed.has(host, &[guest("1", A, &[]), guest("2", B, &[])])
        .await;
    assert_eq!(bed.matches(host).await, [Some(one), Some(two)]);
    crate::devices::archive(&mut *bed.conn, one, None)
        .await
        .unwrap();
    assert_eq!(bed.matches(host).await, [None, Some(two)]);
    crate::devices::archive(&mut *bed.conn, host, None)
        .await
        .unwrap();
    // At once, not only when it is worked out.
    assert_eq!(bed.host_of(two).await, None);
    assert_eq!(bed.matches(host).await, [None, None]);
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_report_replaces_the_one_before(pool: PgPool) {
    let mut bed = Bed::new(&pool).await;
    let host = bed.device("", &[200]).await;
    assert_eq!(list(&mut bed.conn, host).await.unwrap(), (vec![], None));
    let mut one = guest("1", A, &[1]);
    let container = Guest {
        kind: GuestKind::Container,
        name: "Alpha".into(),
        ..one.clone()
    };
    // The same id, but not the same kind; and one that came twice.
    bed.has(host, &[one.clone(), container.clone(), container.clone()])
        .await;
    let (guests, at) = list(&mut bed.conn, host).await.unwrap();
    assert!(at.is_some());
    assert_eq!(guests, [(container, None), (one.clone(), None)]);
    one.state = GuestState::Other;
    one.state_word = "prelaunch".into();
    one.started_at = None;
    one.memory_used_bytes = Some(5);
    bed.has(host, std::slice::from_ref(&one)).await;
    let (guests, _) = list(&mut bed.conn, host).await.unwrap();
    assert_eq!(guests, [(one, None)]);
    assert!(forget(&mut bed.conn, host).await.unwrap());
    assert!(!forget(&mut bed.conn, host).await.unwrap());
    assert_eq!(list(&mut bed.conn, host).await.unwrap(), (vec![], None));
}
