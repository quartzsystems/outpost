// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Enrollment, the agents' connections, devices, tokens and the event stream,
//! with the simulated agents of `agent/sim` over a real connection.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{
    TestApp,
    bed::{Bed, Company, PW, SITE_URL, Watch, company, site},
};
use serde_json::{Value, json};
use signing::{Key, Role};
use sim::{Connection, Device, Error, Machine};
use sqlx::PgPool;
use wire::{close, server_message::Body};

fn refusal(r: Result<Device, Error>) -> (u16, String) {
    match r {
        Err(Error::Refused(status, code)) => (status, code),
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("enrolled"),
    }
}

fn closed<T>(r: Result<T, Error>) -> u16 {
    match r {
        Err(Error::Closed(code)) => code,
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("still open"),
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_enrolls_connects_and_reports(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    assert_eq!(device.host, "outpost.example.com");

    let view = bed.view(&device.id).await;
    assert_eq!(view["name"], "sim-00001");
    assert_eq!(view["friendly_name"], "sim-00001");
    assert_eq!(view["company"]["name"], "Acme");
    assert_eq!(view["site"]["name"], "Head office");
    assert_eq!(view["agents"]["rmm"]["online"], false);
    assert_eq!(view["agents"]["rmm"]["first_seen_at"], Value::Null);
    let short_id = view["short_id"].to_string();
    assert_eq!(bed.view(&short_id).await["id"], view["id"]);

    // Each agent has its own connection and its own status.
    let mut rmm = device.connect(Role::Rmm).await.unwrap();
    assert_eq!(rmm.welcome.server_url, SITE_URL);
    let view = bed.view(&device.id).await;
    assert_eq!(view["agents"]["rmm"]["online"], true);
    assert_eq!(view["agents"]["rmm"]["version"], "0.1.0");
    assert_eq!(view["agents"]["remote"]["online"], false);
    assert_eq!(view["last_ip"], "127.0.0.1");
    let remote = device.connect(Role::Remote).await.unwrap();
    assert_eq!(
        bed.view(&device.id).await["agents"]["remote"]["online"],
        true
    );

    // Its own name follows the device, the friendly one does not.
    rmm.send(wire::Facts {
        host_name: "renamed".into(),
        os_family: wire::OsFamily::Linux.into(),
        os_name: "Debian".into(),
        os_version: "13".into(),
        arch: "x86_64".into(),
        device_type: wire::DeviceType::Server.into(),
        is_virtual: false,
        last_user: "sam".into(),
        last_restart: 1_700_000_000,
    })
    .await
    .unwrap();
    let view = bed
        .until(&device.id, "renamed", |v| v["name"] == "renamed")
        .await;
    assert_eq!(view["friendly_name"], "sim-00001");
    assert_eq!(view["device_type"], "server");
    assert_eq!(view["last_user"], "sam");
    assert_eq!(view["last_restart"], "2023-11-14T22:13:20Z");

    remote.close().await;
    let view = bed
        .until(&device.id, "offline", |v| {
            v["agents"]["remote"]["online"] == false
        })
        .await;
    assert!(view["agents"]["remote"]["last_seen_at"].is_string());
    assert_eq!(view["agents"]["rmm"]["online"], true);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn refused_tokens_say_why(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let machine = Machine::number(1);
    let enroll = |token: String| {
        let (server, machine) = (bed.server.clone(), machine.clone());
        async move { refusal(Device::enroll(&server, &token, &machine).await) }
    };
    let want = |code: &str| (403, code.to_owned());

    assert_eq!(enroll("nonsense".into()).await, want("token_invalid"));

    let (id, token) = bed.token_with(&bed.company, json!({})).await;
    let uri = format!("/api/v1/rmm/enrollment-tokens/{id}");
    let res = bed.app.send(Method::DELETE, &uri, None, &bed.admin).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(enroll(token).await, want("token_revoked"));

    let (id, token) = bed.token_with(&bed.company, json!({})).await;
    sqlx::query(
        "update rmm_enrollment_tokens set created_at = now() - interval '9 days',
                expires_at = now() - interval '1 second' where id = $1::uuid",
    )
    .bind(&id)
    .execute(&bed.app.pool)
    .await
    .unwrap();
    assert_eq!(enroll(token).await, want("token_expired"));

    let (_, token) = bed.token_with(&bed.company, json!({ "max_uses": 1 })).await;
    Device::enroll(&bed.server, &token, &Machine::number(2))
        .await
        .unwrap();
    assert_eq!(enroll(token).await, want("token_used_up"));

    // Guessing is slowed down; the counted guesses are the unknown tokens.
    for _ in 1..30 {
        assert_eq!(enroll("nonsense".into()).await, want("token_invalid"));
    }
    assert_eq!(enroll("nonsense".into()).await.0, 429);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn enrolling_again_replaces_the_key_within_one_company_only(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let first = bed.device(1).await;
    let mut old = first.connect(Role::Rmm).await.unwrap();

    // The same machine: the same device, and the old key is out.
    let second = bed.device(1).await;
    assert_eq!(second.id, first.id);
    assert_eq!(closed(old.next().await), close::SUPERSEDED);
    assert_eq!(closed(first.connect(Role::Rmm).await), close::REFUSED);
    second.connect(Role::Rmm).await.unwrap();

    // In another company it is another device.
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let (_, token) = bed.token_with(&globex, json!({})).await;
    let third = Device::enroll(&bed.server, &token, &Machine::number(1))
        .await
        .unwrap();
    assert_ne!(third.id, first.id);
    assert_eq!(bed.view(&third.id).await["company"]["name"], "Globex");
    assert_eq!(bed.view(&first.id).await["company"]["name"], "Acme");

    let actions = bed.actions().await;
    for (action, times) in [("device.enroll", 2), ("device.enroll_again", 1)] {
        assert_eq!(actions.iter().filter(|a| *a == action).count(), times);
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn only_the_devices_own_signature_for_this_server_is_accepted(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let mut device = bed.device(1).await;
    let other = bed.device(2).await;

    let answer = |hello: fn(&Device, &Device, Vec<u8>) -> wire::Hello| {
        let (device, other, server) = (&device, &other, &bed.server);
        async move {
            let (mut c, nonce) = Connection::open(server, Role::Rmm).await.unwrap();
            assert_eq!(nonce.len(), 32);
            c.send(hello(device, other, nonce)).await.unwrap();
            c.next_within(Duration::from_secs(5)).await
        }
    };
    // As it should be.
    let right = answer(|d, _, n| d.hello(Role::Rmm, &n).unwrap()).await;
    assert!(matches!(right, Ok(Body::Welcome(_))));
    // Another device's key; the other agent's role; an old challenge; no such
    // device; not an id.
    type Answer = fn(&Device, &Device, Vec<u8>) -> wire::Hello;
    let wrong: [Answer; 5] = [
        |d, o, n| wire::Hello {
            device_id: d.id.clone(),
            ..o.hello(Role::Rmm, &n).unwrap()
        },
        |d, _, n| d.hello(Role::Remote, &n).unwrap(),
        |d, _, _| d.hello(Role::Rmm, &[7; 32]).unwrap(),
        |d, _, n| wire::Hello {
            device_id: "0190a0a0-0000-7000-8000-000000000000".into(),
            ..d.hello(Role::Rmm, &n).unwrap()
        },
        |d, _, n| wire::Hello {
            device_id: "x".into(),
            ..d.hello(Role::Rmm, &n).unwrap()
        },
    ];
    for hello in wrong {
        assert_eq!(closed(answer(hello).await), close::REFUSED);
    }

    // Signed for another server, which passed the challenge on.
    device.host = "outpost.example.net".into();
    assert_eq!(closed(device.connect(Role::Rmm).await), close::REFUSED);
    device.host = "outpost.example.com".into();

    // Garbage instead of an answer, and afterwards.
    let (mut c, _) = Connection::open(&bed.server, Role::Rmm).await.unwrap();
    c.send_raw(vec![0xff, 0xff]).await.unwrap();
    assert_eq!(closed(c.next().await), close::REFUSED);
    let mut c = device.connect(Role::Rmm).await.unwrap();
    c.send_raw(vec![0xff, 0xff]).await.unwrap();
    assert_eq!(closed(c.next().await), close::REFUSED);

    // Not a WebSocket at all.
    let (status, problem) = bed.app.get("/api/v1/rmm/agent").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{problem}");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_archived_device_is_out_for_good(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let token = bed.token().await;
    let machine = Machine::number(1);
    let device = Device::enroll(&bed.server, &token, &machine).await.unwrap();
    let mut rmm = device.connect(Role::Rmm).await.unwrap();
    let mut remote = device.connect(Role::Remote).await.unwrap();

    let uri = format!("/api/v1/rmm/devices/{}", device.id);
    let archive = format!("{uri}/archive");
    let res = bed.app.send(Method::POST, &archive, None, &bed.admin).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(res.json()["agents"]["rmm"]["online"], false);
    assert_eq!(closed(rmm.next().await), close::REVOKED);
    assert_eq!(closed(remote.next().await), close::REVOKED);
    for role in Role::ALL {
        assert_eq!(closed(device.connect(role).await), close::REVOKED);
    }

    // Not with the old key, whatever the token; with a new one it is a new
    // device.
    let again = Key::from_base64(&device.key.to_base64()).unwrap();
    assert_eq!(
        refusal(Device::enroll_with(&bed.server, &token, &machine, again).await).1,
        "device_revoked"
    );
    let new = Device::enroll(&bed.server, &token, &machine).await.unwrap();
    assert_ne!(new.id, device.id);

    // It left the list, and nothing about it changes any more.
    let (_, page) = bed.app.get_as("/api/v1/rmm/devices", &bed.admin).await;
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["id"], new.id.as_str());
    let res = bed.app.send(Method::POST, &archive, None, &bed.admin).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    let body = json!({ "friendly_name": "x" });
    let res = bed
        .app
        .send(Method::PATCH, &uri, Some(body), &bed.admin)
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
}

/// The order that comes next, checked as a device checks it.
async fn next_order(c: &mut Connection, device: &Device) -> String {
    loop {
        let Body::Uninstall(order) = c.next_within(Duration::from_secs(5)).await.unwrap() else {
            continue;
        };
        signing::Command {
            purpose: signing::Purpose::Uninstall,
            device_id: &device.id,
            id: &order.order_id,
            expires_at: order.expires_at,
            content: &[],
        }
        .verify(&device.command_key, &order.signature, sim::now_ms() / 1000)
        .unwrap();
        return order.order_id;
    }
}

fn answer(order: &str, kind: wire::uninstall_state::Kind, reason: &str) -> wire::UninstallState {
    wire::UninstallState {
        order_id: order.to_owned(),
        kind: kind.into(),
        reason: reason.to_owned(),
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_is_uninstalled_when_it_connects(pool: PgPool) {
    use wire::uninstall_state::Kind;

    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    // So that the server knows whose commands it takes, and then it is off.
    device.connect_ready().await.unwrap().close().await;
    let ids = json!({ "device_ids": [device.id] });
    let order = "/devices/uninstall";
    let done = bed.ok(Method::POST, order, Some(ids.clone())).await;
    assert_eq!(done["devices"], 1);
    // One at a time.
    let done = bed.ok(Method::POST, order, Some(ids.clone())).await;
    assert_eq!(done["devices"], 0);
    let view = bed.view(&device.id).await;
    assert_eq!(view["uninstall"]["state"], "pending");
    assert_eq!(view["archived_at"], Value::Null);
    let (_, page) = bed.app.get_as("/api/v1/rmm/devices", &bed.admin).await;
    assert_eq!(page["items"][0]["uninstall"]["state"], "pending");

    // It comes again on each connection until the device answers.
    let mut first = device.connect_ready().await.unwrap();
    let id = next_order(&mut first, &device).await;
    first.close().await;
    let mut rmm = device.connect_ready().await.unwrap();
    let mut remote = device.connect(Role::Remote).await.unwrap();
    assert_eq!(next_order(&mut rmm, &device).await, id);
    rmm.send(answer(&id, Kind::Starting, "")).await.unwrap();
    loop {
        if let Err(e) = rmm.next().await {
            assert_eq!(closed::<()>(Err(e)), close::REVOKED);
            break;
        }
    }
    assert_eq!(closed(remote.next().await), close::REVOKED);
    let view = bed.view(&device.id).await;
    assert!(view["archived_at"].is_string());
    assert_eq!(view["uninstall"], Value::Null);
    let reason = view["archive_reason"].as_str().unwrap();
    assert!(reason.starts_with("Uninstalled by "), "{reason}");
    assert_eq!(closed(device.connect(Role::Rmm).await), close::REVOKED);
    let actions = bed.actions().await;
    for action in ["device.uninstall", "device.archive"] {
        let count = actions.iter().filter(|a| *a == action).count();
        assert_eq!(count, 1, "{action}");
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn an_order_to_uninstall_is_taken_back_or_fails(pool: PgPool) {
    use wire::uninstall_state::Kind;

    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let ids = json!({ "device_ids": [device.id] });
    let (order, cancel) = ("/devices/uninstall", "/devices/uninstall/cancel");
    let mut rmm = device.connect_ready().await.unwrap();
    // Known to take commands once this is stored.
    let known = "select count(*) from rmm_devices where command_key is not null";
    while sqlx::query_scalar::<_, i64>(known)
        .fetch_one(&bed.app.pool)
        .await
        .unwrap()
        == 0
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // At once, while it is connected.
    bed.ok(Method::POST, order, Some(ids.clone())).await;
    let id = next_order(&mut rmm, &device).await;
    let done = bed.ok(Method::POST, cancel, Some(ids.clone())).await;
    assert_eq!(done["devices"], 1);
    let told = |b: Body| matches!(b, Body::CancelUninstall(c) if c.order_id == id);
    while !told(rmm.next_within(Duration::from_secs(5)).await.unwrap()) {}
    assert_eq!(bed.view(&device.id).await["uninstall"], Value::Null);
    // It answered too late: it is told again, and stays.
    rmm.send(answer(&id, Kind::Starting, "")).await.unwrap();
    while !told(rmm.next_within(Duration::from_secs(5)).await.unwrap()) {}
    assert_eq!(bed.view(&device.id).await["archived_at"], Value::Null);

    // It cannot, and says why.
    bed.ok(Method::POST, order, Some(ids.clone())).await;
    let second = next_order(&mut rmm, &device).await;
    assert_ne!(second, id);
    rmm.send(answer(&second, Kind::Failed, "no uninstaller"))
        .await
        .unwrap();
    let view = bed
        .until(&device.id, "failed", |v| {
            v["uninstall"]["state"] == "failed"
        })
        .await;
    assert_eq!(view["uninstall"]["reason"], "no uninstaller");
    assert_eq!(view["archived_at"], Value::Null);

    // Ordered again, it refuses.
    let done = bed.ok(Method::POST, order, Some(ids.clone())).await;
    assert_eq!(done["devices"], 1);
    let third = next_order(&mut rmm, &device).await;
    rmm.send(wire::CommandRefused {
        purpose: wire::command_refused::Purpose::Uninstall.into(),
        id: third,
        reason: "the signature is wrong".into(),
    })
    .await
    .unwrap();
    let view = bed
        .until(&device.id, "refused", |v| {
            v["uninstall"]["state"] == "failed"
        })
        .await;
    assert_eq!(
        view["uninstall"]["reason"],
        "the device refused it: the signature is wrong"
    );
    bed.ok(Method::POST, cancel, Some(ids)).await;
    assert_eq!(bed.view(&device.id).await["uninstall"], Value::Null);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn devices_are_renamed_moved_searched_and_sorted(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let (a, b) = (bed.device(1).await, bed.device(2).await);
    let branch = site(&bed.app, &bed.admin, &bed.company.id, "Branch").await;
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let patch = |id: &str, body: Value| {
        let uri = format!("/api/v1/rmm/devices/{id}");
        let bed = &bed;
        async move {
            bed.app
                .send(Method::PATCH, &uri, Some(body), &bed.admin)
                .await
        }
    };

    let res = patch(
        &a.id,
        json!({ "friendly_name": " Reception ", "site_id": branch }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert_eq!(res.json()["friendly_name"], "Reception");
    assert_eq!(res.json()["name"], "sim-00001");
    assert_eq!(res.json()["site"]["name"], "Branch");
    // Changing nothing is not worth a row.
    let res = patch(&a.id, json!({ "friendly_name": "Reception" })).await;
    assert_eq!(res.status, StatusCode::OK);
    let updates = |all: Vec<String>| all.iter().filter(|a| *a == "device.update").count();
    assert_eq!(updates(bed.actions().await), 1);

    for bad in [
        json!({ "friendly_name": " " }),
        json!({ "site_id": globex.site }),
    ] {
        let res = patch(&a.id, bad).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    let list = |query: &str| {
        let uri = format!("/api/v1/rmm/devices?{query}");
        let bed = &bed;
        async move {
            let (status, page) = bed.app.get_as(&uri, &bed.admin).await;
            assert_eq!(status, StatusCode::OK, "{page}");
            let ids: Vec<String> = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["id"].as_str().unwrap().to_owned())
                .collect();
            (ids, page["matching"].clone(), page["total"].clone())
        }
    };
    let (ida, idb) = (a.id.clone(), b.id.clone());
    assert_eq!(
        list("").await,
        (vec![ida.clone(), idb.clone()], json!(2), json!(2))
    );
    assert_eq!(
        list("sort=name&order=desc").await.0,
        vec![idb.clone(), ida.clone()]
    );
    assert_eq!(
        list("q=recep").await,
        (vec![ida.clone()], json!(1), json!(2))
    );
    assert_eq!(list("limit=1&offset=1").await.0, vec![idb]);
    assert_eq!(
        list(&format!("company_id={}", globex.id)).await,
        (vec![], json!(0), json!(0))
    );

    // A site keeps its devices: it goes only once they have moved.
    let uri = format!("/api/v1/companies/{}/sites/{branch}", bed.company.id);
    let res = bed.app.send(Method::DELETE, &uri, None, &bed.admin).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.json()["code"], "site_has_devices");
    let res = patch(&a.id, json!({ "site_id": bed.company.site })).await;
    assert_eq!(res.status, StatusCode::OK);
    let res = bed.app.send(Method::DELETE, &uri, None, &bed.admin).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let (_, sites) = bed
        .app
        .get_as(
            &format!("/api/v1/companies/{}/sites", bed.company.id),
            &bed.admin,
        )
        .await;
    assert_eq!(sites.as_array().unwrap().len(), 1);
    assert_eq!(sites[0]["device_count"], 2);
    assert_eq!(sites[0]["is_primary"], true);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn tokens_need_a_site_url_and_are_listed_and_revoked(pool: PgPool) {
    let app = TestApp::new(pool);
    app.create_user("admin@example.com", PW, model::Role::Admin)
        .await;
    let s = app.login("admin@example.com", PW).await;
    let acme = company(&app, &s, "Acme").await;
    let uri = "/api/v1/rmm/enrollment-tokens";
    let body = json!({ "company_id": acme.id, "site_id": acme.site, "name": "Laptops" });

    let res = app.send(Method::POST, uri, Some(body.clone()), &s).await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    assert_eq!(res.json()["code"], "site_url_required");
    app.set_site_url("http://outpost.example.com", &s).await;
    let res = app.send(Method::POST, uri, Some(body.clone()), &s).await;
    assert_eq!(res.json()["code"], "site_url_required");
    app.set_site_url(SITE_URL, &s).await;
    let res = app.send(Method::POST, uri, Some(body), &s).await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.json());
    let created = res.json();
    let installers = created["installers"].as_array().unwrap();
    let systems: Vec<_> = installers.iter().map(|i| &i["system"]).collect();
    assert_eq!(systems, ["windows", "macos", "linux"]);
    let link = installers[2]["download_url"].as_str().unwrap();
    let secret = link
        .strip_prefix("https://outpost.example.com/download/outpost-setup/linux?token=")
        .unwrap();
    assert_eq!(secret.len(), 43);
    assert_eq!(
        installers[2]["command"],
        format!(
            "curl -fsSL 'https://outpost.example.com/install/unix.sh?token={secret}' | sudo sh"
        )
    );
    assert_eq!(
        installers[0]["command"],
        format!(
            "powershell -ExecutionPolicy Bypass -Command \"irm \
             'https://outpost.example.com/install/windows.ps1?token={secret}' | iex\""
        )
    );

    // Never shown again, nor kept.
    let (_, list) = app.get_as(uri, &s).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["name"], "Laptops");
    assert_eq!(list[0]["uses"], 0);
    assert_eq!(list[0]["max_uses"], Value::Null);
    assert!(!list.to_string().contains(secret));

    // One in use survives being replaced, but not being revoked.
    let server = app.serve().await;
    Device::enroll(&server, secret, &Machine::number(1))
        .await
        .unwrap();
    let one = format!("{uri}/{}", list[0]["id"].as_str().unwrap());
    let unused = format!("{one}?if_unused=true");
    let res = app.send(Method::DELETE, &unused, None, &s).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get_as(uri, &s).await.1[0]["uses"], 1);
    let res = app.send(Method::DELETE, &one, None, &s).await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(app.get_as(uri, &s).await.1, json!([]));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn access_follows_companies_and_devices_manage(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let mine = bed.device(1).await;
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let (theirs_token, token) = bed.token_with(&globex, json!({})).await;
    let theirs = Device::enroll(&bed.server, &token, &Machine::number(2))
        .await
        .unwrap();
    let (mine_token, _) = bed.token_with(&bed.company, json!({})).await;

    let mut users = Vec::new();
    for (email, role) in [
        ("reader@example.com", model::Role::ReadOnly),
        ("manager@example.com", model::Role::Manager),
    ] {
        let user = bed.app.create_user(email, PW, role).await;
        let res = bed
            .app
            .send(
                Method::PATCH,
                &format!("/api/v1/users/{}", user.id),
                Some(json!({ "all_companies": false, "company_ids": [bed.company.id] })),
                &bed.admin,
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        users.push(bed.app.login(email, PW).await);
    }
    let [reader, manager] = &users[..] else {
        unreachable!()
    };

    let dev = |d: &Device| format!("/api/v1/rmm/devices/{}", d.id);
    let tokens = "/api/v1/rmm/enrollment-tokens";
    for s in [reader, manager] {
        let (_, page) = bed.app.get_as("/api/v1/rmm/devices", s).await;
        assert_eq!(page["total"], 1);
        assert_eq!(page["items"][0]["id"], mine.id.as_str());
        assert_eq!(bed.app.get_as(&dev(&mine), s).await.0, StatusCode::OK);
        let (status, _) = bed.app.get_as(&dev(&theirs), s).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let uri = format!("/api/v1/rmm/devices?company_id={}", globex.id);
        assert_eq!(bed.app.get_as(&uri, s).await.0, StatusCode::NOT_FOUND);
    }

    let new = |c: &Company| json!({ "company_id": c.id, "site_id": c.site });
    let rename = json!({ "friendly_name": "x" });
    let requests = |device: &Device, token: &str, c: &Company| {
        [
            (Method::PATCH, dev(device), Some(rename.clone())),
            (
                Method::POST,
                "/api/v1/rmm/devices/uninstall".to_owned(),
                Some(json!({ "device_ids": [device.id] })),
            ),
            (
                Method::POST,
                "/api/v1/rmm/devices/uninstall/cancel".to_owned(),
                Some(json!({ "device_ids": [device.id] })),
            ),
            (Method::POST, format!("{}/archive", dev(device)), None),
            (Method::POST, tokens.to_owned(), Some(new(c))),
            (Method::DELETE, format!("{tokens}/{token}"), None),
        ]
    };
    for (method, uri, body) in requests(&mine, &mine_token, &bed.company) {
        let res = bed.app.send(method, &uri, body, reader).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{uri}");
    }
    assert_eq!(
        bed.app.get_as(tokens, reader).await.0,
        StatusCode::FORBIDDEN
    );
    for s in [reader, manager] {
        for (method, uri, body) in requests(&theirs, &theirs_token, &globex) {
            let res = bed.app.send(method, &uri, body, s).await;
            assert_eq!(res.status, StatusCode::NOT_FOUND, "{uri}");
        }
    }

    let (_, list) = bed.app.get_as(tokens, manager).await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .all(|t| t["company_name"] == "Acme")
    );
    for (method, uri, body) in requests(&mine, &mine_token, &bed.company) {
        let res = bed.app.send(method, &uri, body, manager).await;
        assert!(res.status.is_success(), "{uri}: {}", res.json());
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn the_event_stream_tells_what_changes(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let outsider = bed
        .app
        .create_user("reader@example.com", PW, model::Role::ReadOnly)
        .await;
    let res = bed
        .app
        .send(
            Method::PATCH,
            &format!("/api/v1/users/{}", outsider.id),
            Some(json!({ "all_companies": false, "company_ids": [] })),
            &bed.admin,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let outsider = bed.app.login("reader@example.com", PW).await;

    let mut watch = Watch::open(&bed.app, &bed.admin).await;
    let mut blind = Watch::open(&bed.app, &outsider).await;

    let device = bed.device(1).await;
    let event = watch.next().await.unwrap();
    assert_eq!(event["type"], "updated");
    assert_eq!(event["device"]["name"], "sim-00001");

    let connection = device.connect(Role::Rmm).await.unwrap();
    let event = watch.next().await.unwrap();
    assert_eq!(event["type"], "status");
    assert_eq!(event["device_id"], device.id.as_str());
    assert_eq!(event["agent"], "rmm");
    assert_eq!(event["online"], true);
    connection.close().await;
    assert_eq!(watch.next().await.unwrap()["online"], false);

    let uri = format!("/api/v1/rmm/devices/{}/archive", device.id);
    bed.app.send(Method::POST, &uri, None, &bed.admin).await;
    let event = watch.next().await.unwrap();
    assert_eq!(event, json!({ "type": "removed", "device_id": device.id }));

    // Stopping ends the streams; the one who may see nothing saw nothing.
    bed.app.state.agents.close(Duration::from_secs(5)).await;
    assert_eq!(watch.next().await, None);
    assert_eq!(blind.next().await, None);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn agents_hear_of_a_new_address_and_of_the_end(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let mut device = bed.device(1).await;
    let mut connection = device.connect(Role::Rmm).await.unwrap();
    bed.app
        .set_site_url("https://new.example.com", &bed.admin)
        .await;
    match connection.next().await.unwrap() {
        Body::ServerUrlChanged(c) => assert_eq!(c.server_url, "https://new.example.com"),
        other => panic!("{other:?}"),
    }
    // Both names work until it has used the new one; then only that.
    drop(device.connect(Role::Remote).await.unwrap());
    device.host = "new.example.com".into();
    let mut connection = device.connect(Role::Rmm).await.unwrap();
    device.host = "outpost.example.com".into();
    assert_eq!(closed(device.connect(Role::Remote).await), close::REFUSED);

    connection
        .send(wire::UpdateProblem {
            kind: wire::update_problem::Kind::RolledBack.into(),
            version: "0.2.0".into(),
            reason: "it did not connect".into(),
        })
        .await
        .unwrap();
    connection.send(wire::Heartbeat {}).await.unwrap();
    let mut found = false;
    for _ in 0..200 {
        found = bed
            .actions()
            .await
            .contains(&"device.update_rolled_back".to_owned());
        if found {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(found, "the failed update is in the audit log");

    let ending = tokio::spawn(async move { closed(connection.next().await) });
    bed.app.state.agents.close(Duration::from_secs(5)).await;
    assert_eq!(ending.await.unwrap(), close::GOING_AWAY);
    let view = bed.view(&device.id).await;
    assert_eq!(view["agents"]["rmm"]["online"], false);
    assert!(view["agents"]["rmm"]["last_seen_at"].is_string());
}

/// A directory of agents, the installers among them, as a package has it.
fn agents_dir(key: &Key) -> tempfile::TempDir {
    use signing::manifest::{
        Binary, MANIFEST_FILE, Manifest, SIGNATURE_FILE, System, all, file_name, sign,
    };
    let dir = tempfile::tempdir().unwrap();
    let mut binaries = Vec::new();
    // As in a release: there is no viewer for macOS yet.
    let ready = |(program, system): &(&str, System)| {
        *system != System::Macos || !program.starts_with("outpost-viewer")
    };
    for (program, system) in all().filter(ready) {
        let file = file_name(program, system);
        let bytes = format!("{program} for {system}");
        std::fs::write(dir.path().join(&file), &bytes).unwrap();
        binaries.push(Binary {
            program: program.into(),
            system,
            arch: system.arch().into(),
            version: "9.9.9".into(),
            file,
            size: bytes.len() as u64,
            sha256: signing::sha256_hex(bytes.as_bytes()),
        });
    }
    let version = "9.9.9".into();
    let json = Manifest { version, binaries }.to_json().unwrap();
    std::fs::write(dir.path().join(SIGNATURE_FILE), sign(&json, key)).unwrap();
    std::fs::write(dir.path().join(MANIFEST_FILE), json).unwrap();
    dir
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_token_opens_the_installer_and_its_scripts(pool: PgPool) {
    let key = Key::generate().unwrap();
    let dir = agents_dir(&key);
    let bed = Bed::with(TestApp::with_agents(pool, dir.path())).await;
    let token = bed.token().await;
    let get = |uri: String| {
        let app = &bed.app;
        async move { app.request(Method::GET, &uri, None, &[]).await }
    };
    let text = |r: &common::TestResponse| String::from_utf8(r.body.clone()).unwrap();

    for (system, extension) in [("windows", ".exe"), ("macos", ""), ("linux", "")] {
        let uri = format!("/download/outpost-setup/{system}");
        let res = get(format!("{uri}?token={token}")).await;
        assert_eq!(res.status, StatusCode::OK);
        assert_eq!(text(&res), format!("outpost-setup for {system}"));
        assert_eq!(
            res.headers["content-disposition"],
            format!(
                "attachment; filename=\"outpost-setup--outpost.example.com--{token}{extension}\""
            )
        );
        for uri in [uri.clone(), format!("{uri}?token=wrong")] {
            let res = get(uri).await;
            assert_eq!(res.status, StatusCode::FORBIDDEN);
            assert_eq!(res.json()["code"], "token_invalid");
        }
    }
    let res = get(format!("/download/outpost-setup/beos?token={token}")).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    for (file, systems) in [
        ("unix.sh", &["linux", "macos"][..]),
        ("windows.ps1", &["windows"][..]),
    ] {
        let res = get(format!("/install/{file}?token={token}")).await;
        let script = text(&res);
        assert!(script.contains(&format!("'{SITE_URL}'")), "{script}");
        assert!(script.contains(&format!("'{token}'")));
        for system in systems {
            let hash = signing::sha256_hex(format!("outpost-setup for {system}").as_bytes());
            assert!(script.contains(&hash), "{system}");
        }
        for placeholder in ["@URL", "@TOKEN", "@SHA"] {
            assert!(!script.contains(placeholder), "{placeholder}");
        }
        // A refusal has to run, and say why; it repeats nothing it was sent.
        let res = get(format!("/install/{file}?token=%27%3Breboot")).await;
        assert_eq!(res.status, StatusCode::OK);
        let script = text(&res);
        assert!(script.contains("token is not valid"), "{script}");
        assert!(!script.contains("reboot") && !script.contains(SITE_URL));
    }

    // The agents themselves are for everybody, but only they.
    let res = get("/download/agent/manifest.json".into()).await;
    let signature = get("/download/agent/manifest.sig".into()).await;
    signing::manifest::Manifest::verify(&res.body, &text(&signature), &key.public()).unwrap();
    let res = get("/download/agent/outpost-agent-linux-x86_64".into()).await;
    assert_eq!(text(&res), "outpost-agent for linux");
    for other in ["..%2FCargo.toml", "nothing"] {
        let res = get(format!("/download/agent/{other}")).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{other}");
    }

    // So are the viewers there are.
    for (which, program, saved) in [
        (
            "windows",
            "outpost-viewer for windows",
            "outpost-viewer.exe",
        ),
        ("linux", "outpost-viewer for linux", "outpost-viewer"),
        (
            "linux.deb",
            "outpost-viewer-deb for linux",
            "outpost-viewer.deb",
        ),
        (
            "linux.rpm",
            "outpost-viewer-rpm for linux",
            "outpost-viewer.rpm",
        ),
    ] {
        let res = get(format!("/download/viewer/{which}")).await;
        assert_eq!(text(&res), program);
        let named = format!("attachment; filename=\"{saved}\"");
        assert_eq!(res.headers["content-disposition"], named);
    }
    for none in ["macos", "beos"] {
        let res = get(format!("/download/viewer/{none}")).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{none}");
    }

    // Whoever connects is told of the version.
    let device = bed.device(1).await;
    let connection = device.connect(Role::Rmm).await.unwrap();
    assert_eq!(connection.welcome.agent_version, "9.9.9");
    assert_eq!(connection.welcome.update_spread_seconds, 60);
}

#[test]
fn a_damaged_directory_of_agents_is_noticed() {
    let key = Key::generate().unwrap();
    let dir = agents_dir(&key);
    assert!(http::files::AgentFiles::load(dir.path()).unwrap().is_some());
    let file = dir.path().join("outpost-agent-linux-x86_64");
    std::fs::write(&file, "short").unwrap();
    assert!(http::files::AgentFiles::load(dir.path()).is_err());
    std::fs::remove_file(&file).unwrap();
    assert!(http::files::AgentFiles::load(dir.path()).is_err());
    let empty = tempfile::tempdir().unwrap();
    assert!(
        http::files::AgentFiles::load(empty.path())
            .unwrap()
            .is_none()
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_device_is_given_the_present_command_key(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let device = bed.device(1).await;
    let mut agent = device.connect(Role::Rmm).await.unwrap();
    let sent = async |agent: &mut Connection| match agent.next().await.unwrap() {
        Body::CommandKey(key) => key,
        other => panic!("{other:?}"),
    };

    // One enrolled before there was a command key gets it without a
    // signature: it has nothing to check one with.
    agent
        .send(wire::CommandKeyTrusted::default())
        .await
        .unwrap();
    let key = sent(&mut agent).await;
    assert_eq!(key.public_key, device.command_key.to_bytes());
    assert!(key.signature.is_empty());

    // Nobody can vouch for it to one that trusts a stranger's.
    let stranger = Key::generate().unwrap().public().to_bytes().to_vec();
    agent
        .send(wire::CommandKeyTrusted {
            public_key: stranger,
        })
        .await
        .unwrap();
    agent
        .send(wire::CommandKeyTrusted {
            public_key: device.command_key.to_bytes().to_vec(),
        })
        .await
        .unwrap();
    agent
        .send(wire::CommandRefused {
            purpose: wire::command_refused::Purpose::Job.into(),
            id: "a".into(),
            reason: "the signature does not match".into(),
        })
        .await
        .unwrap();
    for _ in 0..200 {
        if bed
            .actions()
            .await
            .contains(&"device.command_refused".to_owned())
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let trusted: Option<Vec<u8>> = sqlx::query_scalar("select command_key from rmm_devices")
        .fetch_one(&bed.app.pool)
        .await
        .unwrap();
    assert_eq!(trusted.unwrap(), device.command_key.to_bytes());
    let detail: Value =
        sqlx::query_scalar("select detail from audit_log where action = 'device.command_refused'")
            .fetch_one(&bed.app.pool)
            .await
            .unwrap();
    assert_eq!(detail["command"], "task");
}
