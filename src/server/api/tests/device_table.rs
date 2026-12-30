// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The table of devices: searching it by anything, within what a person may
//! see, and people's own views of it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use axum::http::{Method, StatusCode};
use common::{Session, bed::Bed, bed::company};
use model::Role;
use serde_json::{Value, json};
use sim::{Device, Machine};
use sqlx::PgPool;

/// What a search suggests to somebody: the fields, and for each the texts.
async fn suggested(bed: &Bed, s: &Session, query: &str) -> Vec<(String, Vec<String>)> {
    let uri = format!("/api/v1/rmm/device-search?{query}");
    let (status, found) = bed.app.get_as(&uri, s).await;
    assert_eq!(status, StatusCode::OK, "{found}");
    let texts = |g: &Value| {
        let items = g["items"].as_array().unwrap().iter();
        items
            .map(|i| i["text"].as_str().unwrap().to_owned())
            .collect()
    };
    let groups = found["groups"].as_array().unwrap().iter();
    groups
        .map(|g| (g["field"].as_str().unwrap().to_owned(), texts(g)))
        .collect()
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_search_never_leaves_what_a_person_may_see(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    let mine = bed.device(1).await;
    let secret = bed.token_with(&globex, json!({})).await.1;
    let theirs = Device::enroll(&bed.server, &secret, &Machine::number(2))
        .await
        .unwrap();
    let reader = bed
        .limited("reader@example.com", Role::ReadOnly, &[&bed.company.id])
        .await;
    sqlx::query("update rmm_devices set last_user = 'grace ' || name")
        .execute(&bed.app.pool)
        .await
        .unwrap();

    let all = suggested(&bed, &bed.admin, "q=grace").await;
    let both = ["grace sim-00001", "grace sim-00002"].map(str::to_owned);
    assert_eq!(all, [("last_user".to_owned(), both.to_vec())]);
    let some = suggested(&bed, &reader, "q=grace").await;
    assert_eq!(some, [("last_user".to_owned(), both[..1].to_vec())]);
    assert!(suggested(&bed, &reader, "q=globex").await.is_empty());
    let at = format!("q=grace&company_id={}", globex.id);
    let on_a_page = suggested(&bed, &bed.admin, &at).await;
    assert_eq!(on_a_page, [("last_user".to_owned(), both[1..].to_vec())]);
    // One character says too little.
    assert!(suggested(&bed, &bed.admin, "q=g").await.is_empty());

    for uri in [
        format!("/api/v1/rmm/device-search?{at}"),
        format!(
            "/api/v1/rmm/device-search?q=grace&group_id={}",
            uuid::Uuid::now_v7()
        ),
    ] {
        let (status, _) = bed.app.get_as(&uri, &reader).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }
    // The filters go no further either.
    for (s, query, expected) in [
        (&bed.admin, "last_user=grace%20sim-00002".to_owned(), 1),
        (&reader, "last_user=grace%20sim-00002".to_owned(), 0),
        (&reader, format!("in_company={}", globex.id), 0),
        (&reader, "q=grace".to_owned(), 1),
        (&bed.admin, "found_in=site&found=office".to_owned(), 2),
    ] {
        let uri = format!("/api/v1/rmm/devices?extras=true&{query}");
        let (status, page) = bed.app.get_as(&uri, s).await;
        assert_eq!(status, StatusCode::OK, "{page}");
        assert_eq!(page["matching"], expected, "{query}");
        assert_eq!(page["extras"].as_array().unwrap().len(), expected);
        for item in page["items"].as_array().unwrap() {
            let id = item["id"].as_str().unwrap();
            assert!(id == mine.id || id == theirs.id);
        }
    }
    let (status, _) = bed.app.get("/api/v1/rmm/device-search?q=grace").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

fn view(name: &str) -> Value {
    json!({
        "name": name, "description": "", "opens_first": false, "density": "normal",
        "rows_per_page": 50, "sort": "name", "descending": false, "refresh_seconds": 0,
        "columns": ["memory", "company"], "conditions": [],
    })
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn a_view_is_its_owners_alone(pool: PgPool) {
    let bed = Bed::new(pool).await;
    let globex = company(&bed.app, &bed.admin, "Globex").await;
    bed.device(1).await;
    let secret = bed.token_with(&globex, json!({})).await.1;
    Device::enroll(&bed.server, &secret, &Machine::number(2))
        .await
        .unwrap();
    let reader = bed
        .limited("reader@example.com", Role::ReadOnly, &[&bed.company.id])
        .await;
    let send = |s, method, uri: String, body| {
        let app = &bed.app;
        async move {
            let res = app
                .send(method, &format!("/api/v1/rmm/device-views{uri}"), body, s)
                .await;
            let body = if res.status == StatusCode::NO_CONTENT {
                Value::Null
            } else {
                res.json()
            };
            (res.status.as_u16(), body)
        }
    };
    let names = async |s| {
        let (_, all) = send(s, Method::GET, String::new(), None).await;
        let items = all["items"].as_array().unwrap().clone();
        items
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // One that may see little can have views of that.
    let mut seen = view("Named sim");
    seen["conditions"] =
        json!([{ "column": "name", "operator": "starts_with", "values": ["sim-"] }]);
    let (status, theirs) = send(&reader, Method::POST, String::new(), Some(seen.clone())).await;
    assert_eq!(status, 201, "{theirs}");
    assert_eq!(theirs["columns"], json!(["memory", "company"]));
    let theirs = theirs["id"].as_str().unwrap().to_owned();
    let list = format!("/api/v1/rmm/devices?view={theirs}");
    let search = format!("/api/v1/rmm/device-search?q=sim&view={theirs}");
    let (status, page) = bed.app.get_as(&list, &reader).await;
    assert_eq!((status, &page["matching"]), (StatusCode::OK, &json!(1)));
    assert_eq!(bed.app.get_as(&search, &reader).await.0, StatusCode::OK);

    // Nobody else gets at it, an administrator included.
    for uri in [&list, &search] {
        let (status, _) = bed.app.get_as(uri, &bed.admin).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    let at = format!("/{theirs}");
    let star = Some(json!({ "starred": true }));
    for (method, uri, body) in [
        (Method::PUT, at.clone(), Some(seen.clone())),
        (Method::PUT, format!("{at}/star"), star.clone()),
        (Method::DELETE, at.clone(), None),
    ] {
        assert_eq!(send(&bed.admin, method, uri, body).await.0, 404);
    }
    assert!(names(&bed.admin).await.is_empty());

    // Starred ones first, in the order they were; one at most opens first.
    let mut ids = Vec::new();
    for name in ["C", "a", "B"] {
        let mut new = view(name);
        new["opens_first"] = json!(true);
        let (status, made) = send(&bed.admin, Method::POST, String::new(), Some(new)).await;
        assert_eq!(status, 201);
        ids.push(made["id"].as_str().unwrap().to_owned());
    }
    assert_eq!(names(&bed.admin).await, ["a", "B", "C"]);
    for id in [&ids[0], &ids[2], &ids[0]] {
        let (status, _) = send(&bed.admin, Method::PUT, format!("/{id}/star"), star.clone()).await;
        assert_eq!(status, 200);
    }
    assert_eq!(names(&bed.admin).await, ["C", "B", "a"]);
    let (_, all) = send(&bed.admin, Method::GET, String::new(), None).await;
    let first = |v: &Value| v["opens_first"] == true;
    let items = all["items"].as_array().unwrap();
    assert_eq!(items.iter().filter(|v| first(v)).count(), 1);
    assert!(first(&items[1]), "the last one saved");

    let (status, saved) = send(
        &bed.admin,
        Method::PUT,
        format!("/{}", ids[0]),
        Some(view("Changed")),
    )
    .await;
    assert_eq!((status, &saved["starred"]), (200, &json!(true)));
    for (key, bad) in [
        ("name", json!(" ")),
        ("rows_per_page", json!(1)),
        ("columns", json!(["name"])),
        ("columns", json!(["name; drop table users"])),
        (
            "conditions",
            json!([{ "column": "memory", "operator": "is", "values": ["1"] }]),
        ),
    ] {
        let mut wrong = view("x");
        wrong[key] = bad;
        let (status, _) = send(&bed.admin, Method::POST, String::new(), Some(wrong)).await;
        assert!((400..=422).contains(&status), "{key}: {status}");
    }
    let (status, _) = send(&bed.admin, Method::DELETE, format!("/{}", ids[0]), None).await;
    assert_eq!(status, 204);
    assert_eq!(names(&bed.admin).await, ["B", "a"]);

    // Fifty, and no more.
    for n in 2..50 {
        let new = Some(view(&n.to_string()));
        assert_eq!(
            send(&bed.admin, Method::POST, String::new(), new).await.0,
            201
        );
    }
    let (status, _) = send(&bed.admin, Method::POST, String::new(), Some(view("51"))).await;
    assert_eq!(status, 422);
    let actions = bed.actions().await;
    for action in ["create", "update", "star", "delete"] {
        let action = format!("device_view.{action}");
        assert!(actions.contains(&action), "{action}");
    }
}

const SEEDED: i64 = 10_000;

/// 10,000 devices of 100 companies with 5 sites each, with everything a table
/// shows: hardware, storage, updates, alerts and groups.
async fn seed(bed: &Bed) {
    bed.device(1).await;
    for sql in [
        "insert into companies (id, name)
         select gen_random_uuid(), 'Company ' || i || ' ' || (array['Bakery','Clinic','Legal',
             'Works','School'])[1 + i % 5] from generate_series(1, 100) i",
        "insert into company_sites (id, company_id, name, address_1, is_primary)
         select gen_random_uuid(), c.id, (array['Head office','Depot','Branch','Shop','Lab'])[n]
             || ' ' || left(md5(c.id::text || n), 4), '1 Main St', false
         from companies c, generate_series(1, 5) n where c.name like 'Company %'",
        "insert into rmm_devices
         select (jsonb_populate_record(d, jsonb_build_object(
             'id', gen_random_uuid(), 'short_id', 800000000 + i, 'company_id', s.company_id,
             'site_id', s.id, 'name', 'PC-' || upper(left(md5(i::text), 6)),
             'friendly_name', 'Desk ' || i, 'last_user', 'user' || i % 3000,
             'os_name', (array['Windows 11 Pro','Windows 10 Pro','Windows Server 2022 Standard',
                               'Debian GNU/Linux'])[1 + i % 4],
             'os_version', (10 + i % 30)::text || '.' || i % 7,
             'device_type', case when i % 4 = 2 then 'server' else 'desktop' end,
             'rmm_version', '0.1.' || i % 3, 'rmm_last_seen_at', now() - make_interval(mins => i),
             'last_restart_at', now() - make_interval(hours => i),
             'public_key', '\\x' || encode(sha256(i::text::bytea), 'hex'),
             'machine_id_hash', '\\x' || encode(sha256(('m' || i)::bytea), 'hex')))).*
         from rmm_devices d, generate_series(1, 9999) i
         join (select id, company_id, row_number() over (order by id) as n
               from company_sites where name not like '%office') s on s.n = 1 + i % 400
         where d.name = 'sim-00001'",
        "insert into rmm_device_hardware (device_id, sha256, manufacturer, model, serial_number,
             firmware_version, cpu_model, cpu_cores, cpu_threads, memory_bytes, disks, volumes,
             adapters, ip_addresses, mac_addresses)
         select id, sha256(id::text::bytea), (array['Dell Inc.','HP','LENOVO'])[1 + n % 3],
             'Model ' || n % 90, upper(left(md5(id::text), 7)), '1', 'Core i' || 3 + n % 6, 8, 16,
             (8::bigint << (n % 4)::int) << 30, '[]', '[]', '[]',
             '10.' || n % 200 || '.' || n % 250 || '.' || n % 254 || ' 192.168.1.' || n % 254,
             regexp_replace(left(md5('mac' || id::text), 12), '(..)(?!$)', '\\1:', 'g')
         from (select id, row_number() over (order by id) as n from rmm_devices) d",
        "insert into rmm_device_storage (device_id, at, volumes, total_bytes, free_bytes)
         select id, now(), '[]', 500::bigint << 30, (random() * 400)::bigint << 30
         from rmm_devices",
        "insert into rmm_device_patching (device_id, available, installed, pending, missing,
             assessed_at)
         select id, true, 50, (random() * 5)::int, (random() * 3)::int, now() from rmm_devices",
        "insert into rmm_groups (id, name, description, created_by)
         select gen_random_uuid(), 'Group ' || i, '', (select id from users limit 1)
         from generate_series(1, 20) i",
        "insert into rmm_group_members (group_id, device_id)
         select g.id, d.id from rmm_groups g, rmm_devices d where random() < 0.1",
        "insert into rmm_alerts (id, device_id, company_id, site_id, policy_id, check_id,
             check_name, severity, message, opened_at, closed_at, close_reason)
         select gen_random_uuid(), d.id, d.company_id, d.site_id, p.id, gen_random_uuid(), 'CPU',
             case when random() < 0.3 then 'critical' else 'warning' end, 'Busy', now(),
             case when n > 1 then now() end, case when n > 1 then 'passed' end
         from rmm_devices d, generate_series(1, 5) n, (select id from rmm_policies limit 1) p
         where random() < 0.4",
        "analyze",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&bed.app.pool)
            .await
            .unwrap_or_else(|e| panic!("{e}: {sql}"));
    }
}

/// Asks for each of these twenty times; the 95th percentile of the slowest.
async fn slowest(bed: &Bed, uris: &[String]) -> std::time::Duration {
    let mut worst = std::time::Duration::ZERO;
    for uri in uris {
        let mut took = Vec::new();
        for _ in 0..20 {
            let start = std::time::Instant::now();
            let (status, answer) = bed.app.get_as(uri, &bed.admin).await;
            took.push(start.elapsed());
            assert_eq!(status, StatusCode::OK, "{answer}");
        }
        took.sort_unstable();
        println!("{:>7.1?} median {:>7.1?} p95  {uri}", took[9], took[18]);
        worst = worst.max(took[18]);
    }
    worst
}

/// `just measure-tables`: with 10,000 devices the list answers within 200 ms
/// and a search within 100 ms, at the 95th percentile.
#[sqlx::test(migrator = "db::MIGRATOR")]
#[ignore = "measures; it needs a quiet computer"]
async fn measure_tables_of_10_000_devices(pool: PgPool) {
    let bed = Bed::new(pool).await;
    seed(&bed).await;
    let list = |query: &str| format!("/api/v1/rmm/devices?extras=true&limit=100&{query}");
    let (_, page) = bed.app.get_as(&list(""), &bed.admin).await;
    assert_eq!(page["total"], SEEDED);
    let mut lists: Vec<String> = model::DeviceColumn::ALL
        .iter()
        .map(|c| list(&format!("sort={}&order=desc", c.as_str())))
        .collect();
    lists.extend(
        [
            "q=pc-a",
            "q=user12%20dell",
            "q=zzzz",
            "offset=9900",
            "found_in=os&found=11",
        ]
        .map(list),
    );
    // Views with many conditions at once, and one that a third of them meet.
    for conditions in [
        json!([
            { "column": "groups", "operator": "does_not_contain", "values": ["group 7"] },
            { "column": "ip_addresses", "operator": "starts_with", "values": ["10.1"] },
            { "column": "alerts", "operator": "less", "values": ["3"] },
            { "column": "update_policy", "operator": "is_empty", "values": [] },
            { "column": "free_storage", "operator": "greater", "values": ["50"] },
            { "column": "pending", "operator": "not_equal", "values": ["2"] },
            { "column": "status", "operator": "none_of", "values": ["online"] },
            { "column": "last_seen", "operator": "last_days", "values": ["30"] },
            { "column": "model", "operator": "contains", "values": ["model"] },
            { "column": "company", "operator": "is_not", "values": ["Acme"] },
        ]),
        json!([{ "column": "manufacturer", "operator": "is", "values": ["hp"] }]),
    ] {
        let mut new = view("Measured");
        new["conditions"] = conditions;
        let made = bed.ok(Method::POST, "/device-views", Some(new)).await;
        let id = made["id"].as_str().unwrap();
        for sort in ["alerts", "groups", "agent_version", "package"] {
            lists.push(list(&format!("view={id}&sort={sort}")));
        }
        lists.push(list(&format!("view={id}&q=user1%20works")));
    }
    let searches: Vec<String> = [
        "co",
        "user1",
        "user2999",
        "10.1",
        "pc-a1",
        "windows",
        "model%204",
        "zzzz",
        "a7",
        "depot",
    ]
    .iter()
    .map(|q| format!("/api/v1/rmm/device-search?q={q}"))
    .collect();
    let list = slowest(&bed, &lists).await;
    let search = slowest(&bed, &searches).await;
    println!("the list {list:.1?}, a search {search:.1?}");
    assert!(list.as_millis() < 200, "the list took {list:?}");
    assert!(search.as_millis() < 100, "a search took {search:?}");
}
