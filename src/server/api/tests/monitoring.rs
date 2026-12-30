// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What devices measure and notice, from their connection to the API.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::bed::{Bed, Watch};
use serde_json::{Value, json};
use signing::Role;
use sim::Connection;
use sqlx::PgPool;
use wire::{Acknowledge, Minute, Queue, Record, Records, record, server_message::Body};

const SOON: Duration = Duration::from_secs(5);

fn now() -> i64 {
    sim::now_ms() / 1000
}

fn minute(at: i64, cpu: f64) -> Minute {
    Minute {
        at,
        cpu_percent: cpu,
        cpu_percent_max: cpu + 1.0,
        memory_used: 4e9,
        memory_used_max: 5e9,
        memory_total: 16 << 30,
        volumes: vec![wire::VolumeUse {
            name: "C:".into(),
            used: 60,
            total: 100,
        }],
        ..Minute::default()
    }
}

/// These minutes as records numbered from `first`.
fn minutes(queue_id: u64, first: u64, minutes: Vec<Minute>) -> Records {
    Records {
        queue: Queue::Minutes.into(),
        queue_id,
        records: (first..)
            .zip(minutes)
            .map(|(sequence, m)| Record {
                sequence,
                body: Some(record::Body::Minute(m)),
            })
            .collect(),
    }
}

async fn acknowledged(c: &mut Connection) -> Acknowledge {
    loop {
        if let Body::Acknowledge(a) = c.next_within(SOON).await.unwrap() {
            return a;
        }
    }
}

impl Bed {
    /// With the server's own jobs running.
    async fn running(pool: PgPool) -> Self {
        let bed = Self::new(pool).await;
        tokio::spawn(bed.app.state.rmm.clone().run());
        bed
    }

    async fn history(&self, device: &str, metric: &str, range: &str) -> Value {
        let uri = format!("/devices/{device}/metrics?metric={metric}&range={range}");
        self.ok(Method::GET, &uri, None).await
    }
}

fn points(history: &Value, series: usize) -> Vec<(i64, f64)> {
    history["series"][series]["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| (p["at"].as_i64().unwrap(), p["value"].as_f64().unwrap()))
        .collect()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn minutes_are_stored_once_and_shown(pool: PgPool) {
    let bed = Bed::running(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let start = now().div_euclid(60) * 60 - 600;
    let batch = |from: i64, to: i64| {
        minutes(
            7,
            u64::try_from(from).unwrap(),
            (from..=to)
                .map(|n| minute(start + n * 60, n as f64))
                .collect(),
        )
    };
    c.send(batch(1, 3)).await.unwrap();
    let a = acknowledged(&mut c).await;
    assert_eq!((a.queue(), a.queue_id, a.sequence), (Queue::Minutes, 7, 3));
    // Its acknowledgement was lost: the same again, and one more.
    c.send(batch(1, 4)).await.unwrap();
    assert_eq!(acknowledged(&mut c).await.sequence, 4);

    let cpu = bed.history(&device.id, "cpu", "1h").await;
    assert_eq!(cpu["step"], 60);
    assert_eq!(cpu["series"][0]["kind"], "average");
    assert_eq!(cpu["series"][1]["kind"], "maximum");
    let expected: Vec<_> = (1..=4).map(|n| (start + n * 60, n as f64)).collect();
    assert_eq!(points(&cpu, 0), expected);
    assert_eq!(points(&cpu, 1)[0].1, 2.0);
    let disk = bed.history(&device.id, "disk", "24h").await;
    assert_eq!(disk["series"][0]["label"], "C:");
    assert_eq!(disk["series"][0]["kind"], "used");
    assert_eq!(points(&disk, 1)[0].1, 100.0);

    let week = bed.history(&device.id, "cpu", "7d").await;
    assert_eq!(week["step"], 3600);
    let hours = points(&week, 0);
    assert!(hours.len() <= 2 && hours.iter().all(|(at, _)| at % 3600 == 0));

    let uri = format!(
        "/api/v1/rmm/devices/{}/metrics?metric=cpu&range=9y",
        device.id
    );
    let (status, _) = bed.app.get_as(&uri, &bed.admin).await;
    assert!(status.is_client_error());
    let outsider = bed
        .limited("reader@example.com", model::Role::ReadOnly, &[])
        .await;
    let uri = uri.replace("9y", "1h");
    let (status, _) = bed.app.get_as(&uri, &outsider).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn nonsense_is_taken_and_not_kept(pool: PgPool) {
    let bed = Bed::running(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let mut odd = minute(now() - 60, f64::NAN);
    odd.volumes[0].name = "\0\u{7}".into();
    let mut records = minutes(
        9,
        1,
        vec![
            odd,
            minute(i64::MAX, 1.0),
            minute(-1, 1.0),
            minute(now() + 86_400, 1.0),
            minute(now() - 20 * 86_400, 1.0),
        ],
    );
    records.records.push(Record {
        sequence: 6,
        body: None,
    });
    c.send(records).await.unwrap();
    assert_eq!(acknowledged(&mut c).await.sequence, 6);
    let cpu = bed.history(&device.id, "cpu", "30d").await;
    assert_eq!(cpu["series"], json!([]));
    let memory = bed.history(&device.id, "memory", "30d").await;
    assert_eq!(points(&memory, 0).len(), 1);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_wrong_clock_is_corrected(pool: PgPool) {
    let bed = Bed::running(pool).await;
    let mut device = bed.device(1).await;
    device.clock_ms = Some(sim::now_ms() - 5 * 86_400_000);
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let at = now() - 5 * 86_400 - 120;
    c.send(minutes(1, 1, vec![minute(at, 5.0)])).await.unwrap();
    acknowledged(&mut c).await;
    let cpu = bed.history(&device.id, "cpu", "1h").await;
    let (at, _) = points(&cpu, 0)[0];
    assert!((now() - 200..=now() - 60).contains(&at));
}

fn sample(at_ms: i64, cpu: f64) -> wire::Sample {
    wire::Sample {
        at_ms,
        cpu_percent: cpu,
        ..wire::Sample::default()
    }
}

async fn stream(c: &mut Connection) -> u32 {
    loop {
        if let Body::Stream(s) = c.next_within(SOON).await.unwrap() {
            return s.interval_seconds;
        }
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn samples_reach_those_who_watch(pool: PgPool) {
    let bed = Bed::running(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let other = bed
        .limited("sam@example.com", model::Role::ReadOnly, &[&bed.company.id])
        .await;
    let mut mine = Watch::open(&bed.app, &bed.admin).await;
    let mut theirs = Watch::open(&bed.app, &other).await;

    let uri = format!("/devices/{}/watch", device.id);
    bed.ok(Method::POST, &uri, Some(json!({ "replay": true })))
        .await;
    assert_eq!(stream(&mut c).await, 5);
    let at = sim::now_ms();
    let samples = vec![sample(at - 5000, 1.0), sample(at, f64::INFINITY)];
    c.send(wire::LiveSamples { samples }).await.unwrap();
    let event = mine.next_of("samples").await;
    assert_eq!(event["device_id"], device.id.as_str());
    assert_eq!(event["samples"][0]["at"], at - 5000);
    assert_eq!(event["samples"][0]["cpu_percent"], 1.0);
    assert_eq!(event["samples"][1]["cpu_percent"], 0.0);

    // The other one sees the device, and did not ask: the next thing they
    // hear is something else.
    bed.ok(Method::POST, &uri, Some(json!({ "fast": true })))
        .await;
    assert_eq!(stream(&mut c).await, 1);

    // The agent comes back while its page is open.
    c.close().await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    assert_eq!(stream(&mut c).await, 1);
    assert_eq!(theirs.next().await.unwrap()["type"], "status");

    let outsider = bed
        .limited("none@example.com", model::Role::ReadOnly, &[])
        .await;
    let res = bed
        .app
        .send(
            Method::POST,
            &format!("/api/v1/rmm{uri}"),
            Some(json!({})),
            &outsider,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_agent_nobody_watches_is_told_to_stop(pool: PgPool) {
    let bed = Bed::running(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    c.send(wire::LiveSamples::default()).await.unwrap();
    assert_eq!(stream(&mut c).await, 0);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_inventory_is_fetched_when_it_differs(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut c = device.connect(Role::Rmm).await.unwrap();
    let uri = format!("/devices/{}/hardware", device.id);
    assert_eq!(
        bed.ok(Method::GET, &uri, None).await["hardware"],
        Value::Null
    );

    let sha256 = vec![7; 32];
    let hash = wire::InventoryHash {
        sha256: sha256.clone(),
        leases: vec![wire::Lease {
            adapter: "eth0".into(),
            obtained: 1_700_000_000,
            expires: 1_700_086_400,
        }],
    };
    c.send(hash.clone()).await.unwrap();
    let wanted = c.next_within(SOON).await.unwrap();
    assert!(matches!(wanted, Body::InventoryWanted(_)));
    let program = |name: &str| wire::Software {
        name: name.into(),
        version: "1".into(),
        installed_on: "2026-03-04".into(),
        ..wire::Software::default()
    };
    let part = |index, last, hardware, software| wire::InventoryPart {
        sha256: sha256.clone(),
        index,
        last,
        hardware,
        software,
    };
    let hardware = wire::Hardware {
        model: "R650".into(),
        disks: vec![wire::Disk {
            model: "NVMe".into(),
            size_bytes: 1 << 40,
            kind: wire::disk::Kind::Ssd.into(),
        }],
        adapters: vec![wire::Adapter {
            name: "eth0".into(),
            ip_addresses: vec!["192.0.2.7".into()],
            subnets: vec!["255.255.255.0".into()],
            gateways: vec!["192.0.2.1".into()],
            dhcp_enabled: Some(true),
            dhcp_server: "192.0.2.1".into(),
            ..wire::Adapter::default()
        }],
        peripherals: Some(wire::Peripherals {
            items: vec![wire::Peripheral {
                kind: wire::peripheral::Kind::Keyboard.into(),
                name: "K120".into(),
                ..wire::Peripheral::default()
            }],
        }),
        user_accounts: Some(wire::UserAccounts {
            items: vec![wire::UserAccount {
                name: "ada".into(),
                kind: wire::user_account::Kind::Administrator.into(),
                enabled: Some(true),
                locked: None,
            }],
        }),
        shares: Some(wire::Shares::default()),
        not_available: vec![wire::Section::Tpm.into(), 99],
        ..wire::Hardware::default()
    };
    // Begun and broken off, then as a whole.
    let first = part(0, false, Some(hardware), vec![program("zsh\0")]);
    c.send(first.clone()).await.unwrap();
    c.send(first).await.unwrap();
    c.send(part(1, true, None, vec![program("bash"), program(" ")]))
        .await
        .unwrap();
    // The answer to this comes after the parts were stored: none is wanted.
    c.send(hash).await.unwrap();
    c.send(wire::InventoryHash {
        sha256: vec![8; 32],
        leases: Vec::new(),
    })
    .await
    .unwrap();
    let wanted = c.next_within(SOON).await.unwrap();
    assert!(matches!(wanted, Body::InventoryWanted(_)));

    let shown = bed.ok(Method::GET, &uri, None).await;
    assert_eq!(shown["hardware"]["model"], "R650");
    let h = &shown["hardware"];
    assert_eq!(h["disks"][0]["kind"], "ssd");
    assert_eq!(h["adapters"][0]["subnets"][0], "255.255.255.0");
    // It came with the hash alone.
    assert_eq!(h["adapters"][0]["lease_expires"], "2023-11-15T22:13:20Z");
    assert_eq!(h["peripherals"][0]["kind"], "keyboard");
    assert_eq!(h["user_accounts"][0]["locked"], Value::Null);
    assert_eq!(h["shares"], json!([]));
    // Neither there nor said to be missing: an older agent's.
    assert_eq!(h["graphics_cards"], Value::Null);
    assert_eq!(h["not_available"], json!(["tpm"]));
    let uri = format!("/devices/{}/software", device.id);
    let shown = bed.ok(Method::GET, &uri, None).await;
    let names: Vec<_> = shown["items"].as_array().unwrap().iter().collect();
    assert_eq!(names.len(), 2);
    assert_eq!(names[0]["name"], "bash");
    assert_eq!(names[1]["name"], "zsh");
    assert_eq!(names[1]["installed_on"], "2026-03-04");
}
