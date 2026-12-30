// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

#![allow(clippy::unwrap_used)]

use model::{AgentKind, DeviceFacts, DeviceType, ViewCondition, ViewOperator as Op};
use sqlx::PgPool;

use super::*;
use crate::{
    devices::{Connected, archive, connected, set_friendly_name},
    enrollment::tests::{enroll, facts, second_site, site},
    inventory::{Adapter, Hardware, Sections},
};

struct Bed {
    acme: CompanyId,
    hq: SiteId,
    globex: CompanyId,
    /// alpha and bravo are Acme's, a third, charlie, is Globex'.
    alpha: DeviceId,
    bravo: DeviceId,

    now: Presence,
}

/// alpha is a Windows desktop with everything known, bravo a Linux server
/// that was never heard of again, charlie one with other hardware.
async fn bed(conn: &mut PgConnection) -> Bed {
    let (acme, hq) = site(conn, "Acme 100%", "HQ").await;
    let depot = second_site(conn, acme, "Depot").await;
    let (globex, main) = site(conn, "Globex", "Main").await;
    let desktop = DeviceFacts {
        os_name: "Windows 11 Pro".into(),
        os_version: "24H2 (26100.1742)".into(),
        device_type: DeviceType::Desktop,
        is_virtual: false,
        last_user: Some("grace".into()),
        ..facts("alpha")
    };
    let alpha = enroll(conn, acme, hq, 1, &desktop).await;
    let bravo = enroll(conn, acme, depot, 2, &facts("bravo")).await;
    let other = DeviceFacts {
        last_user: Some("GRACIE".into()),
        os_version: "9".into(),
        ..facts("charlie")
    };
    let charlie = enroll(conn, globex, main, 3, &other).await;
    set_friendly_name(&mut *conn, alpha, "Front desk")
        .await
        .unwrap();
    let hello = Connected {
        agent: AgentKind::Rmm,
        version: "0.10.0",
        public_key: &[1; 32],
        server_host: "a.example",
        ip: None,
        clock_offset: None,
    };
    assert!(connected(&mut *conn, alpha, &hello).await.unwrap());
    let nic = |mac: &str, ips: &[&str]| Adapter {
        name: "eth0".into(),
        hardware_address: mac.into(),
        ip_addresses: ips.iter().map(|&ip| ip.to_owned()).collect(),
        subnets: Vec::new(),
        gateways: Vec::new(),
        dhcp_enabled: None,
        dhcp_server: String::new(),
    };
    for (device, model, serial, gb, adapters) in [
        (
            alpha,
            "OptiPlex",
            "SN-1",
            16,
            vec![
                nic("00:1a:2b", &["10.0.0.10", "fd00::1"]),
                nic("00:1a:2b", &["not an address"]),
            ],
        ),
        (
            charlie,
            "PowerEdge",
            "SN-2",
            8,
            vec![nic("aa:bb:cc", &["10.0.0.9"])],
        ),
    ] {
        let h = Hardware {
            manufacturer: "Dell".into(),
            model: model.into(),
            serial_number: serial.into(),
            cpu_model: "Xeon".into(),
            memory_bytes: gb << 30,
            adapters,
            ..Hardware::default()
        };
        crate::inventory::replace(conn, device, &[1; 32], &h, &Sections::default(), &[])
            .await
            .unwrap();
    }
    for sql in [
        "insert into rmm_device_storage (device_id, at, volumes, total_bytes, free_bytes)
         select id, now(), '[]', 100::bigint << 30, 25::bigint << 30
         from rmm_devices where name = 'alpha'",
        "insert into rmm_device_patching (device_id, available, installed, pending, missing,
                                          restart_pending_since, assessed_at)
         select id, true, 9, 1, 0, now(), now() - interval '5 hours'
         from rmm_devices where name = 'alpha'",
        "update rmm_devices set last_restart_at = '2026-03-04T12:00:00Z' where name = 'alpha'",
        "update rmm_devices set last_restart_at = '2026-03-09T12:00:00Z' where name = 'charlie'",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    Bed {
        acme,
        hq,
        globex,
        alpha,
        bravo,

        now: Presence {
            online: vec![alpha, charlie],
            remote: vec![alpha, charlie],
            in_session: vec![charlie],
        },
    }
}

/// The devices' names in order, how many match and how many there are.
async fn names(conn: &mut PgConnection, bed: &Bed, q: &ListQuery<'_>) -> (Vec<String>, i64, i64) {
    let page = list(conn, q, &bed.now).await.unwrap();
    let names = page.devices.into_iter().map(|d| d.facts.host_name);
    (names.collect(), page.matching, page.total)
}

fn all() -> ListQuery<'static> {
    ListQuery {
        limit: 50,
        ..ListQuery::default()
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn every_column_sorts_both_ways(pool: PgPool) {
    let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
    let bed = bed(conn).await;
    for &sort in DeviceColumn::ALL {
        for descending in [false, true] {
            let q = ListQuery {
                sort,
                descending,
                ..all()
            };
            let (names, ..) = names(conn, &bed, &q).await;
            assert_eq!(names.len(), 3, "{sort:?}");
        }
    }
    use DeviceColumn as C;
    for (sort, descending, expected) in [
        (C::Name, true, "charlie bravo alpha"),
        (C::FriendlyName, false, "bravo charlie alpha"),
        (C::Company, true, "charlie alpha bravo"),
        // What is not known comes last, both ways.
        (C::LastRestart, false, "alpha charlie bravo"),
        (C::LastRestart, true, "charlie alpha bravo"),
        (C::LastUser, true, "charlie alpha bravo"),
        // 9 before 12, and .9 before .10.
        (C::Os, false, "charlie bravo alpha"),
        (C::Os, true, "alpha bravo charlie"),
        (C::IpAddresses, false, "charlie alpha bravo"),
        (C::Memory, true, "alpha charlie bravo"),
        (C::Status, false, "alpha charlie bravo"),
        (C::Status, true, "bravo alpha charlie"),
        (C::Remote, false, "charlie alpha bravo"),
        (C::Compliance, false, "alpha bravo charlie"),
    ] {
        let q = ListQuery {
            sort,
            descending,
            ..all()
        };
        let (names, ..) = names(conn, &bed, &q).await;
        assert_eq!(names.join(" "), expected, "{sort:?} {descending}");
    }
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn every_operator_asks_what_it_says(pool: PgPool) {
    use DeviceColumn as C;
    let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
    let bed = bed(conn).await;
    for sql in [
        "insert into rmm_groups (id, name, description, created_by)
         select gen_random_uuid(), 'Front office', '', id from users limit 1",
        "insert into rmm_group_members (group_id, device_id)
         select g.id, d.id from rmm_groups g, rmm_devices d where d.name = 'alpha'",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    for (column, operator, values, expected) in [
        (C::Name, Op::Is, &["ALPHA"][..], "alpha"),
        (C::Name, Op::Is, &["alph"], ""),
        (C::Name, Op::IsNot, &["alpha"], "bravo charlie"),
        (C::Company, Op::Contains, &["0%"], "alpha bravo"),
        // A wildcard is only itself.
        (C::Name, Op::Contains, &["%"], ""),
        (C::Name, Op::StartsWith, &["a_"], ""),
        (C::LastUser, Op::StartsWith, &["gra"], "alpha charlie"),
        (C::LastUser, Op::IsNot, &["grace"], "bravo charlie"),
        (C::LastUser, Op::DoesNotContain, &["ie"], "alpha bravo"),
        (C::LastUser, Op::IsEmpty, &[], "bravo"),
        (C::SerialNumber, Op::IsEmpty, &[], "bravo"),
        (C::SerialNumber, Op::IsNotEmpty, &[], "alpha charlie"),
        (C::Os, Op::Is, &["windows 11 pro"], "alpha"),
        (C::OsVersion, Op::Contains, &["26100"], "alpha"),
        (C::AgentVersion, Op::Is, &["0.10.0"], "alpha"),
        (C::Site, Op::Is, &["depot"], "bravo"),
        (C::Groups, Op::Is, &["front office"], "alpha"),
        (C::Groups, Op::StartsWith, &["front"], "alpha"),
        (C::Groups, Op::DoesNotContain, &["front"], "bravo charlie"),
        (C::Groups, Op::IsEmpty, &[], "bravo charlie"),
        (C::Groups, Op::IsNotEmpty, &[], "alpha"),
        // Of several addresses any one, and each as a whole.
        (C::IpAddresses, Op::Is, &["fd00::1"], "alpha"),
        (C::IpAddresses, Op::Is, &["10.0.0.1"], ""),
        (
            C::IpAddresses,
            Op::StartsWith,
            &["10.0.0."],
            "alpha charlie",
        ),
        (C::IpAddresses, Op::StartsWith, &["0.0"], ""),
        (C::IpAddresses, Op::IsNot, &["10.0.0.9"], "alpha bravo"),
        (C::MacAddresses, Op::Contains, &["BB"], "charlie"),
        (C::Memory, Op::Equal, &["16"], "alpha"),
        (C::Memory, Op::NotEqual, &["16"], "bravo charlie"),
        (C::Memory, Op::Less, &["16"], "charlie"),
        (C::Memory, Op::Greater, &["7.5"], "alpha charlie"),
        (C::FreeStorage, Op::Less, &["30"], "alpha"),
        (C::Storage, Op::Greater, &["99"], "alpha"),
        (C::Alerts, Op::Equal, &["0"], "alpha bravo charlie"),
        (C::Alerts, Op::Greater, &["0"], ""),
        (C::Compliance, Op::Equal, &["90"], "alpha"),
        (C::Pending, Op::Greater, &["0"], "alpha"),
        // Nobody looks after the others' updates: they have no number.
        (C::Missing, Op::Equal, &["0"], "alpha"),
        (C::RestartPending, Op::Yes, &[], "alpha"),
        (C::RestartPending, Op::No, &[], "bravo charlie"),
        (
            C::LastRestart,
            Op::Before,
            &["2026-03-05T00:00:00Z"],
            "alpha",
        ),
        (
            C::LastRestart,
            Op::After,
            &["2026-03-04T00:00:00Z"],
            "charlie",
        ),
        (
            C::LastRestart,
            Op::After,
            &["2026-03-03T00:00:00Z"],
            "alpha charlie",
        ),
        (C::LastRestart, Op::Never, &[], "bravo"),
        (C::LastAssessed, Op::LastHours, &["4"], ""),
        (C::LastAssessed, Op::LastHours, &["6"], "alpha"),
        (C::LastAssessed, Op::LastDays, &["1"], "alpha"),
        (C::EnrolledOn, Op::LastDays, &["1"], "alpha bravo charlie"),
        (C::Status, Op::AnyOf, &["online"], "alpha charlie"),
        (C::Status, Op::NoneOf, &["online"], "bravo"),
        (
            C::Status,
            Op::AnyOf,
            &["online", "offline"],
            "alpha bravo charlie",
        ),
        (C::Remote, Op::AnyOf, &["online"], "alpha"),
        (
            C::Remote,
            Op::AnyOf,
            &["in_session", "offline"],
            "bravo charlie",
        ),
        (C::Remote, Op::NoneOf, &["offline"], "alpha charlie"),
        (
            C::DeviceType,
            Op::AnyOf,
            &["virtual_server"],
            "bravo charlie",
        ),
        (C::DeviceType, Op::NoneOf, &["virtual_server"], "alpha"),
        (C::Package, Op::Is, &["default"], "alpha bravo charlie"),
        (C::EndpointPolicy, Op::IsEmpty, &[], ""),
        (C::UpdatePolicy, Op::IsEmpty, &[], "alpha bravo charlie"),
    ] {
        let condition = ViewCondition {
            column,
            operator,
            values: values.iter().map(|&v| v.to_owned()).collect(),
        };
        let conditions = [(column, condition.test().unwrap())];
        let q = ListQuery {
            filter: Filter {
                conditions: &conditions,
                ..Filter::default()
            },
            ..all()
        };
        let (names, matching, total) = names(conn, &bed, &q).await;
        assert_eq!(names.join(" "), expected, "{condition:?}");
        assert_eq!((matching, total), (names.len() as i64, 3));
    }
}

/// The table finds a device's package and policies in its own way: that has to
/// be the one of everything else.
#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn packages_and_policies_are_those_that_apply(pool: PgPool) {
    use DeviceColumn as C;
    let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
    let bed = bed(conn).await;
    for sql in [
        "insert into rmm_policies (id, name, description, kind, settings)
         select gen_random_uuid(), v.name, '', v.kind, p.settings
         from rmm_policies p,
              (values ('Strict', 'endpoint'), ('Desktops', 'desktop_updates'),
                      ('Servers', 'server_updates')) v (name, kind)
         where p.is_default",
        "insert into rmm_packages (id, name, description, endpoint_policy_id, desktop_policy_id,
                                   server_policy_id)
         select gen_random_uuid(), 'Gold', '', e.id, d.id, s.id
         from rmm_policies e, rmm_policies d, rmm_policies s
         where e.name = 'Strict' and d.name = 'Desktops' and s.name = 'Servers'",
        "insert into rmm_site_packages (site_id, package_id)
         select s.id, k.id from company_sites s, rmm_packages k
         where s.name in ('HQ', 'Depot') and k.name = 'Gold'",
    ] {
        sqlx::query(sql).execute(&mut *conn).await.unwrap();
    }
    let mut seen = Vec::new();
    for d in list(conn, &all(), &bed.now).await.unwrap().devices {
        let p = &d.policy;
        let updates = p.updates.as_ref().map(|u| u.name.clone());
        for (column, name) in [
            (C::Package, Some(p.package.name.clone())),
            (C::EndpointPolicy, Some(p.policy.name.clone())),
            (C::UpdatePolicy, updates.clone()),
        ] {
            let test = name.map_or(ColumnTest::Empty, ColumnTest::Is);
            let conditions = [(column, test)];
            let q = ListQuery {
                filter: Filter {
                    conditions: &conditions,
                    ..Filter::default()
                },
                sort: column,
                ..all()
            };
            let (names, ..) = names(conn, &bed, &q).await;
            assert!(names.contains(&d.facts.host_name), "{conditions:?}");
        }
        seen.push((p.package.name.clone(), updates));
    }
    let gold = |updates: &str| ("Gold".to_owned(), Some(updates.to_owned()));
    assert_eq!(
        seen,
        [gold("Desktops"), gold("Servers"), ("Default".into(), None)]
    );
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_table_is_searched_within_its_scope(pool: PgPool) {
    let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
    let bed = bed(conn).await;
    for (search, expected) in [
        ("", "alpha bravo charlie"),
        ("100%", "alpha bravo"),
        ("depot", "bravo"),
        ("GRAC", "alpha charlie"),
        ("desk front", "alpha"),
        ("sn-2", "charlie"),
        ("fd00", "alpha"),
        ("00-1A", "alpha"),
        ("26100", "alpha"),
        ("optiplex", "alpha"),
        // Each word in any field.
        ("dell globex", "charlie"),
        ("dell nothing", ""),
    ] {
        let q = ListQuery {
            filter: Filter {
                search,
                ..Filter::default()
            },
            ..all()
        };
        assert_eq!(
            names(conn, &bed, &q).await.0.join(" "),
            expected,
            "{search}"
        );
    }
    for (filter, expected) in [
        (
            Filter {
                found: Some((SearchField::LastUser, "grac")),
                ..Filter::default()
            },
            "alpha charlie",
        ),
        (
            Filter {
                found: Some((SearchField::Company, "grac")),
                ..Filter::default()
            },
            "",
        ),
        (
            Filter {
                last_user: Some("grace"),
                ..Filter::default()
            },
            "alpha",
        ),
        (
            Filter {
                os: Some("Debian GNU/Linux 12"),
                ..Filter::default()
            },
            "bravo",
        ),
        (
            Filter {
                model: Some("Dell PowerEdge"),
                ..Filter::default()
            },
            "charlie",
        ),
        (
            Filter {
                site: Some(bed.hq),
                in_company: Some(bed.acme),
                ..Filter::default()
            },
            "alpha",
        ),
    ] {
        let q = ListQuery { filter, ..all() };
        let (names, _, total) = names(conn, &bed, &q).await;
        assert_eq!((names.join(" ").as_str(), total), (expected, 3));
    }

    let only = [bed.acme];
    let theirs = ListQuery {
        scope: Scope {
            only: Some(&only),
            ..Scope::default()
        },
        ..all()
    };
    assert_eq!(names(conn, &bed, &theirs).await.2, 2);
    let mut none = theirs.clone();
    none.scope.company = Some(bed.globex);
    assert_eq!(names(conn, &bed, &none).await, (vec![], 0, 0));
    // Past the last page it still knows how many there are.
    let past = ListQuery {
        offset: 50,
        ..theirs
    };
    assert_eq!(names(conn, &bed, &past).await, (vec![], 2, 2));

    archive(&mut *conn, bed.bravo, None).await.unwrap();
    assert_eq!(names(conn, &bed, &all()).await.0, ["alpha", "charlie"]);
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn a_search_suggests_what_it_could_mean(pool: PgPool) {
    let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
    let bed = bed(conn).await;
    let everyone = Scope::default();
    let suggested = async |conn: &mut PgConnection, scope: &Scope<'_>, text: &str, most| {
        let found = suggest(conn, scope, &[], text, most, &bed.now)
            .await
            .unwrap();
        found
            .into_iter()
            .map(|g| {
                let items: Vec<String> = g
                    .items
                    .iter()
                    .map(|i| {
                        let of = i.of.as_deref().unwrap_or("-");
                        let n = i.devices.map_or("opens".to_owned(), |n| n.to_string());
                        assert_eq!(i.short_id.is_some(), i.devices.is_none());
                        format!("{}/{of}/{n}", i.text)
                    })
                    .collect();
                (g.field, items.join(", "), g.total)
            })
            .collect::<Vec<_>>()
    };
    use SearchField as F;
    for (text, field, items) in [
        ("acme", F::Company, "Acme 100%/-/2"),
        ("depo", F::Site, "Depot/Acme 100%/1"),
        ("alp", F::Device, "alpha/Front desk/opens"),
        ("front", F::Device, "alpha/Front desk/opens"),
        ("sn-2", F::SerialNumber, "SN-2/charlie/opens"),
        ("10.0.0.9", F::Address, "10.0.0.9/charlie/opens"),
        ("aa-bb", F::Address, "aa:bb:cc/charlie/opens"),
        ("windows", F::Os, "Windows 11 Pro 24H2 (26100.1742)/-/1"),
        ("edge", F::Model, "Dell PowerEdge/-/1"),
    ] {
        assert_eq!(
            suggested(conn, &everyone, text, 5).await,
            [(field, items.to_owned(), 1)],
            "{text}"
        );
    }
    // No more than asked for, and how many there are.
    assert_eq!(
        suggested(conn, &everyone, "grac", 1).await,
        [(F::LastUser, "grace/-/1".to_owned(), 2)]
    );
    assert!(suggested(conn, &everyone, "%", 5).await.len() == 1);

    // Only what the person may see, and only what the page is about.
    let only = [bed.globex];
    let theirs = Scope {
        only: Some(&only),
        ..Scope::default()
    };
    assert_eq!(
        suggested(conn, &theirs, "grac", 5).await,
        [(F::LastUser, "GRACIE/-/1".to_owned(), 1)]
    );
    assert!(suggested(conn, &theirs, "acme", 5).await.is_empty());
    let acmes = Scope {
        company: Some(bed.acme),
        ..Scope::default()
    };
    assert!(suggested(conn, &acmes, "acme", 5).await.is_empty());
}

#[sqlx::test(migrator = "crate::MIGRATOR")]
async fn more_is_known_of_some(pool: PgPool) {
    let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
    let bed = bed(conn).await;
    let mut known = extras(conn, &[bed.alpha, bed.bravo]).await.unwrap();
    known.sort_unstable_by_key(|e| e.device);
    let [alpha, bravo] = &known[..] else {
        panic!("two were asked for");
    };
    assert_eq!(alpha.ip_addresses, ["10.0.0.10", "fd00::1"]);
    assert_eq!(alpha.mac_addresses, ["00:1a:2b"]);
    assert_eq!(alpha.free_bytes, Some(25 << 30));
    assert_eq!((bravo.memory_bytes, bravo.free_bytes), (0, None));
    assert!(bravo.groups.is_empty());
}
