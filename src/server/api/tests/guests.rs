// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The virtual machines on hypervisors, and which devices they are.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::bed::{Bed, Watch, company};
use serde_json::{Value, json};
use signing::Role;
use sim::{Device, Machine};
use sqlx::PgPool;
use wire::guest::{Kind, State};

const UUID: &str = "4c4c4544-0044-4810-8031-b4c04f4a4d32";

fn guest(id: &str, name: &str, state: State) -> wire::Guest {
    wire::Guest {
        kind: Kind::VirtualMachine.into(),
        id: id.into(),
        name: name.into(),
        state: state.into(),
        processors: 2,
        memory_bytes: 4 << 30,
        storage_bytes: 32 << 30,
        uptime_seconds: (state == State::Running).then_some(3600),
        os: "Debian".into(),
        ..wire::Guest::default()
    }
}

fn facts(name: &str, device_type: wire::DeviceType) -> wire::Facts {
    wire::Facts {
        host_name: name.into(),
        os_family: wire::OsFamily::Linux.into(),
        device_type: device_type.into(),
        ..wire::Facts::default()
    }
}

async fn guests(bed: &Bed, id: &str, s: &common::Session) -> Value {
    let uri = format!("/api/v1/rmm/devices/{id}/guests");
    let (status, answer) = bed.app.get_as(&uri, s).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer
}

/// Waits until the answer is as `ok` wants it.
async fn until(bed: &Bed, id: &str, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..200 {
        let answer = guests(bed, id, &bed.admin).await;
        if ok(&answer) {
            return answer;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "not {what} within 5 seconds: {}",
        guests(bed, id, &bed.admin).await
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_hypervisors_guests_are_shown_and_lead_to_their_devices(pool: PgPool) {
    let bed = Bed::new(pool).await;
    tokio::spawn(bed.app.state.rmm.clone().run());
    let other = company(&bed.app, &bed.admin, "Globex").await;
    let host = bed.device(1).await;
    let token = bed.token_with(&other, json!({})).await.1;
    let vm = Device::enroll(&bed.server, &token, &Machine::number(2))
        .await
        .unwrap();
    let mut events = Watch::open(&bed.app, &bed.admin).await;

    let mut c = host.connect(Role::Rmm).await.unwrap();
    c.send(facts("pve-1", wire::DeviceType::Hypervisor))
        .await
        .unwrap();
    bed.until(&host.id, "a hypervisor", |v| {
        v["device_type"] == "hypervisor"
    })
    .await;
    assert_eq!(
        guests(&bed, &host.id, &bed.admin).await,
        json!({ "items": [], "reported_at": null })
    );
    // In two parts.
    let web = wire::Guest {
        system_uuid: UUID.to_uppercase(),
        ..guest("100", "web", State::Running)
    };
    let odd = wire::Guest {
        state_word: "io-error".into(),
        kind: Kind::Container.into(),
        ..guest("101", "Alpha", State::Other)
    };
    let part = |index, last, guests: &[&wire::Guest]| wire::GuestsPart {
        index,
        last,
        guests: guests.iter().map(|g| (*g).clone()).collect(),
    };
    c.send(part(0, false, &[&web])).await.unwrap();
    c.send(part(1, true, &[&odd])).await.unwrap();
    let list = until(&bed, &host.id, "reported", |v| v["items"][1].is_object()).await;
    let (alpha, first) = (&list["items"][0], &list["items"][1]);
    assert_eq!(
        (
            &alpha["state"],
            &alpha["state_word"],
            &alpha["kind"],
            &alpha["started_at"]
        ),
        (
            &json!("other"),
            &json!("io-error"),
            &json!("container"),
            &Value::Null
        )
    );
    assert_eq!(first["name"], "web");
    assert!(first["started_at"].is_string() && first["device"].is_null());
    assert_eq!(
        events.next_of("guests").await["device_ids"],
        json!([host.id])
    );

    // The virtual machine's agent says who it is, in the other byte order.
    let mut v = vm.connect(Role::Rmm).await.unwrap();
    v.send(facts("web", wire::DeviceType::Server))
        .await
        .unwrap();
    v.send(wire::InventoryPart {
        sha256: vec![7; 32],
        last: true,
        hardware: Some(wire::Hardware {
            system_uuid: "44454c4c-4400-1048-8031-b4c04f4a4d32".into(),
            ..wire::Hardware::default()
        }),
        ..wire::InventoryPart::default()
    })
    .await
    .unwrap();
    let list = until(&bed, &host.id, "matched", |v| {
        v["items"][1]["device"].is_object()
    })
    .await;
    let device = &list["items"][1]["device"];
    assert_eq!(
        (&device["id"], &device["name"]),
        (&json!(vm.id), &json!("web"))
    );
    assert_eq!(
        (&device["agent"]["online"], &device["open_alerts"]),
        (&json!(true), &json!(0))
    );
    let told = events.next_of("guests").await["device_ids"].clone();
    assert_eq!(told.as_array().unwrap().len(), 2, "{told}");
    let on = bed
        .ok(
            axum::http::Method::GET,
            &format!("/devices/{}/hypervisor", vm.id),
            None,
        )
        .await;
    assert_eq!(on["hypervisor"]["id"], json!(host.id));
    assert_eq!(on["hypervisor"]["name"], "pve-1");
    let (_, page) = bed
        .app
        .get_as(
            "/api/v1/rmm/devices?extras=true&sort=hypervisor&order=desc",
            &bed.admin,
        )
        .await;
    let named: Vec<&Value> = page["extras"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["hypervisor"]["name"])
        .filter(|n| !n.is_null())
        .collect();
    assert_eq!(named, [&json!("pve-1")]);

    // Whoever may see only the host sees every name, but no link; whoever may
    // see only the virtual machine does not learn where it is.
    let hosts = bed
        .limited(
            "host@example.com",
            model::Role::ReadOnly,
            &[&bed.company.id],
        )
        .await;
    let list = guests(&bed, &host.id, &hosts).await;
    assert_eq!(list["items"][1]["name"], "web");
    assert!(list["items"][1]["device"].is_null(), "{list}");
    let theirs = bed
        .limited("vm@example.com", model::Role::ReadOnly, &[&other.id])
        .await;
    let uri = format!("/api/v1/rmm/devices/{}/hypervisor", vm.id);
    let (status, on) = bed.app.get_as(&uri, &theirs).await;
    assert_eq!(
        (status, on),
        (StatusCode::OK, json!({ "hypervisor": null }))
    );
    let (_, page) = bed
        .app
        .get_as("/api/v1/rmm/devices?extras=true", &theirs)
        .await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert!(page["extras"][0]["hypervisor"].is_null(), "{page}");
    assert!(!page.to_string().contains("pve-1"), "{page}");
    let uri = format!("/api/v1/rmm/devices/{}/guests", host.id);
    assert_eq!(bed.app.get_as(&uri, &theirs).await.0, StatusCode::NOT_FOUND);

    // It loses its role, and what it had with it.
    c.send(facts("pve-1", wire::DeviceType::Server))
        .await
        .unwrap();
    until(&bed, &host.id, "forgotten", |v| v["reported_at"].is_null()).await;
    for _ in 0..200 {
        let (_, on) = bed
            .app
            .get_as(
                &format!("/api/v1/rmm/devices/{}/hypervisor", vm.id),
                &bed.admin,
            )
            .await;
        if on["hypervisor"].is_null() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("still on a hypervisor");
}
