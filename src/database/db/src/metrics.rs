// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What devices measured: stored in batches, a partition for each day.

use std::collections::{HashMap, hash_map::Entry};

use model::{DeviceId, OffsetDateTime};
use serde::{Deserialize, Serialize};
use sqlx::{AssertSqlSafe, PgConnection, PgExecutor};
use time::{Date, Duration, format_description::BorrowedFormatItem, macros::format_description};
use uuid::Uuid;

use crate::Error;

/// As stored in `rmm_metric_samples.metric`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Metric {
    Cpu = 1,
    MemoryUsed = 2,
    MemoryTotal = 3,
    SwapUsed = 4,
    SwapTotal = 5,
    VolumeUsed = 6,
    VolumeTotal = 7,
    Sent = 8,
    Received = 9,
}

impl Metric {
    const ALL: [Self; 9] = [
        Self::Cpu,
        Self::MemoryUsed,
        Self::MemoryTotal,
        Self::SwapUsed,
        Self::SwapTotal,
        Self::VolumeUsed,
        Self::VolumeTotal,
        Self::Sent,
        Self::Received,
    ];

    fn stored(n: i16) -> Result<Self, Error> {
        Self::ALL
            .into_iter()
            .find(|m| *m as i16 == n)
            .ok_or_else(|| Error::Corrupt(format!("metric {n}")))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub at: OffsetDateTime,
    pub metric: Metric,
    /// The volume; otherwise empty.
    pub label: String,
    pub average: f64,
    pub maximum: Option<f64>,
}

/// Records of one device's queue of minutes, in order.
#[derive(Debug, Clone)]
pub struct Batch {
    pub device: DeviceId,
    pub queue_id: i64,
    /// Each with its sequence number.
    pub records: Vec<(i64, Vec<Row>)>,
}

const MINUTES: i16 = 1;
const ALERTS: i16 = 2;
const RUNS: i16 = 3;

/// Notes a record as taken; false if it was before.
fn take(have: &mut HashMap<DeviceId, (i64, i64)>, device: DeviceId, queue: i64, n: i64) -> bool {
    match have.entry(device) {
        Entry::Occupied(mut e) => {
            let (id, last) = *e.get();
            if id == queue && n <= last {
                return false;
            }
            e.insert((queue, n));
        }
        Entry::Vacant(e) => {
            e.insert((queue, n));
        }
    }
    true
}

/// How far the server has these devices' queues, locked until the
/// transaction ends.
async fn progress(
    conn: &mut PgConnection,
    queue: i16,
    devices: &[Uuid],
) -> Result<HashMap<DeviceId, (i64, i64)>, Error> {
    Ok(sqlx::query!(
        "select device_id, queue_id, last_sequence from rmm_device_queues
         where queue = $1 and device_id = any($2)
         order by device_id for update",
        queue,
        devices,
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| {
        (
            DeviceId::from_uuid(r.device_id),
            (r.queue_id, r.last_sequence),
        )
    })
    .collect())
}

async fn note_progress(
    conn: &mut PgConnection,
    queue: i16,
    have: &HashMap<DeviceId, (i64, i64)>,
) -> Result<(), Error> {
    let (mut devices, mut ids, mut last) = (Vec::new(), Vec::new(), Vec::new());
    for (device, (id, n)) in have {
        devices.push(device.as_uuid());
        ids.push(*id);
        last.push(*n);
    }
    sqlx::query!(
        "insert into rmm_device_queues (device_id, queue, queue_id, last_sequence)
         select d, $1, q, n from unnest($2::uuid[], $3::bigint[], $4::bigint[]) as t (d, q, n)
         on conflict (device_id, queue) do update
             set queue_id = excluded.queue_id, last_sequence = excluded.last_sequence",
        queue,
        &devices,
        &ids,
        &last,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Stores what is new in these batches, in one statement. Rows older than
/// `days` days or [`DELIVERED_LATE`], or of the future, are taken but not
/// kept: there may be no partition for them. Call it in a transaction, from one task only.
pub async fn store(conn: &mut PgConnection, batches: &[Batch], days: u16) -> Result<u64, Error> {
    let mut ids: Vec<Uuid> = batches.iter().map(|b| b.device.as_uuid()).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut have = progress(conn, MINUTES, &ids).await?;
    let now = OffsetDateTime::now_utc();
    let oldest = now.date() - Duration::days(DELIVERED_LATE.min(days.into()));
    let (mut devices, mut at, mut metrics) = (Vec::new(), Vec::new(), Vec::new());
    let (mut labels, mut averages, mut maxima) = (Vec::new(), Vec::new(), Vec::new());
    for b in batches {
        for (n, rows) in &b.records {
            if !take(&mut have, b.device, b.queue_id, *n) {
                continue;
            }
            for r in rows {
                let day = r.at.to_offset(time::UtcOffset::UTC).date();
                if day < oldest || r.at > now + Duration::HOUR {
                    continue;
                }
                devices.push(b.device.as_uuid());
                at.push(r.at);
                metrics.push(r.metric as i16);
                labels.push(r.label.clone());
                averages.push(r.average);
                maxima.push(r.maximum);
            }
        }
    }
    // A clock that was set back gives the same minute twice.
    let done = sqlx::query!(
        "insert into rmm_metric_samples (device_id, at, metric, label, average, maximum)
         select * from unnest($1::uuid[], $2::timestamptz[], $3::smallint[], $4::text[],
                              $5::double precision[], $6::double precision[])
         on conflict do nothing",
        &devices,
        &at,
        &metrics,
        &labels,
        &averages,
        &maxima as &[Option<f64>],
    )
    .execute(&mut *conn)
    .await?;
    note_volumes(conn, batches, now).await?;
    note_progress(conn, MINUTES, &have).await?;
    Ok(done.rows_affected())
}

/// How full a volume was when last measured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VolumeUse {
    pub name: String,
    pub used_bytes: i64,
    pub total_bytes: i64,
}

/// What a device's volumes were in one minute's rows.
#[allow(clippy::cast_possible_truncation)]
fn volumes(rows: &[Row]) -> Vec<VolumeUse> {
    let of = |m: Metric| rows.iter().filter(move |r| r.metric == m);
    of(Metric::VolumeTotal)
        .filter_map(|total| {
            let used = of(Metric::VolumeUsed).find(|u| u.label == total.label)?;
            Some(VolumeUse {
                name: total.label.clone(),
                used_bytes: used.average.min(total.average).max(0.0) as i64,
                total_bytes: total.average.max(0.0) as i64,
            })
        })
        .collect()
}

/// Notes how full the volumes are now, unless that was done in the last five
/// minutes and the volumes are the same size.
async fn note_volumes(
    conn: &mut PgConnection,
    batches: &[Batch],
    now: OffsetDateTime,
) -> Result<(), Error> {
    let mut latest: HashMap<Uuid, (OffsetDateTime, Vec<VolumeUse>)> = HashMap::new();
    for b in batches {
        for (_, rows) in &b.records {
            let Some(at) = rows.first().map(|r| r.at) else {
                continue;
            };
            let device = b.device.as_uuid();
            if at > now + Duration::HOUR || latest.get(&device).is_some_and(|(have, _)| *have >= at)
            {
                continue;
            }
            let volumes = volumes(rows);
            if !volumes.is_empty() {
                latest.insert(device, (at, volumes));
            }
        }
    }
    if latest.is_empty() {
        return Ok(());
    }
    // Always in the same order, so that no two writers wait for each other.
    let mut latest: Vec<_> = latest.into_iter().collect();
    latest.sort_unstable_by_key(|(device, _)| *device);
    let (mut devices, mut at, mut all) = (Vec::new(), Vec::new(), Vec::new());
    let (mut total, mut free) = (Vec::new(), Vec::new());
    for (device, (when, volumes)) in latest {
        let sum = |f: fn(&VolumeUse) -> i64| volumes.iter().map(f).fold(0, i64::saturating_add);
        devices.push(device);
        at.push(when);
        total.push(sum(|v| v.total_bytes));
        free.push(sum(|v| v.total_bytes - v.used_bytes));
        all.push(serde_json::to_value(&volumes).map_err(|e| Error::Corrupt(e.to_string()))?);
    }
    sqlx::query!(
        "insert into rmm_device_storage as s (device_id, at, volumes, total_bytes, free_bytes)
         select * from unnest($1::uuid[], $2::timestamptz[], $3::jsonb[], $4::bigint[],
                              $5::bigint[])
         on conflict (device_id) do update
             set at = excluded.at, volumes = excluded.volumes,
                 total_bytes = excluded.total_bytes, free_bytes = excluded.free_bytes
             where excluded.at >= s.at + interval '5 minutes'
                or (excluded.at > s.at and excluded.total_bytes <> s.total_bytes)",
        &devices,
        &at,
        &all,
        &total,
        &free,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// How full a device's volumes were when it last measured them.
pub async fn last_volumes<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Vec<VolumeUse>, Error> {
    sqlx::query_scalar!(
        "select volumes from rmm_device_storage where device_id = $1",
        device.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .map_or(Ok(Vec::new()), |v| {
        serde_json::from_value(v).map_err(|e| Error::Corrupt(e.to_string()))
    })
}

/// Which of these numbers of a device's alert queue are new, noting them all.
/// Call it in the transaction that stores them.
pub(crate) async fn new_alert_records(
    conn: &mut PgConnection,
    device: DeviceId,
    queue_id: i64,
    sequences: &[i64],
) -> Result<Vec<bool>, Error> {
    let mut have = progress(conn, ALERTS, &[device.as_uuid()]).await?;
    let new = sequences
        .iter()
        .map(|n| take(&mut have, device, queue_id, *n))
        .collect();
    note_progress(conn, ALERTS, &have).await?;
    Ok(new)
}

/// Which of these numbers of devices' queues of runs are new, noting them
/// all. Each is a device, its queue's id, and a number. Call it in the
/// transaction that stores them.
pub async fn new_run_records(
    conn: &mut PgConnection,
    records: &[(DeviceId, i64, i64)],
) -> Result<Vec<bool>, Error> {
    let mut devices: Vec<Uuid> = records.iter().map(|(d, ..)| d.as_uuid()).collect();
    devices.sort_unstable();
    devices.dedup();
    let mut have = progress(conn, RUNS, &devices).await?;
    let new = records
        .iter()
        .map(|(device, queue, n)| take(&mut have, *device, *queue, *n))
        .collect();
    note_progress(conn, RUNS, &have).await?;
    Ok(new)
}

/// The days there is a partition for: from `days` days ago to tomorrow.
fn kept(days: u16) -> std::ops::RangeInclusive<Date> {
    let today = OffsetDateTime::now_utc().date();
    today - Duration::days(days.into())..=today + Duration::DAY
}

const NAMED: &[BorrowedFormatItem<'_>] = format_description!("[year][month][day]");
const PARTITION: &str = "rmm_metric_samples_";

/// How far back devices still deliver: their queues hold seven days.
const DELIVERED_LATE: i64 = 8;

/// Makes the partitions that are missing, tomorrow's included, and drops
/// those older than `days` days. Returns how many it made and dropped.
pub async fn keep_partitions(conn: &mut PgConnection, days: u16) -> Result<(u32, u32), Error> {
    let there: Vec<Date> = sqlx::query_scalar!(
        r#"select c.relname as "name!" from pg_inherits i
           join pg_class c on c.oid = i.inhrelid
           where i.inhparent = 'rmm_metric_samples'::regclass"#
    )
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .filter_map(|name| Date::parse(name.strip_prefix(PARTITION)?, NAMED).ok())
    .collect();
    let kept = kept(days);
    let named = |d: Date| {
        d.format(NAMED)
            .map(|d| format!("{PARTITION}{d}"))
            .map_err(|e| Error::Corrupt(e.to_string()))
    };
    let (mut made, mut dropped) = (0, 0);
    let mut day = (*kept.start()).max(*kept.end() - Duration::days(DELIVERED_LATE + 1));
    while day <= *kept.end() {
        if !there.contains(&day) {
            // Nothing in it but dates.
            let sql = format!(
                "create table if not exists {} partition of rmm_metric_samples
                 for values from ('{day} 00:00:00+00') to ('{} 00:00:00+00')",
                named(day)?,
                day + Duration::DAY,
            );
            sqlx::raw_sql(AssertSqlSafe(sql))
                .execute(&mut *conn)
                .await?;
            made += 1;
        }
        day += Duration::DAY;
    }
    for day in there.into_iter().filter(|d| d < kept.start()) {
        let sql = format!("drop table if exists {}", named(day)?);
        sqlx::raw_sql(AssertSqlSafe(sql))
            .execute(&mut *conn)
            .await?;
        dropped += 1;
    }
    Ok((made, dropped))
}

/// One device's `metrics` since `from`, by metric, label and time: as stored,
/// or as the averages of each hour.
pub async fn history<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
    metrics: &[Metric],
    from: OffsetDateTime,
    hourly: bool,
) -> Result<Vec<Row>, Error> {
    let metrics: Vec<i16> = metrics.iter().map(|m| *m as i16).collect();
    sqlx::query!(
        r#"select metric, label,
                  case when $4 then date_trunc('hour', at, 'UTC') else at end as "at!",
                  avg(average) as "average!", max(maximum) as maximum
           from rmm_metric_samples
           where device_id = $1 and metric = any($2) and at >= $3
           group by 1, 2, 3 order by 1, 2, 3"#,
        device.as_uuid(),
        &metrics,
        from,
        hourly,
    )
    .fetch_all(ex)
    .await?
    .into_iter()
    .map(|r| {
        Ok(Row {
            at: r.at,
            metric: Metric::stored(r.metric)?,
            label: r.label,
            average: r.average,
            maximum: r.maximum,
        })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use sqlx::PgPool;

    use super::*;
    use crate::enrollment::tests::{enroll, facts, site};

    fn row(at: OffsetDateTime, average: f64) -> Row {
        Row {
            at,
            metric: Metric::Cpu,
            label: String::new(),
            average,
            maximum: Some(average + 1.0),
        }
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn each_record_is_stored_once(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        keep_partitions(conn, 30).await.unwrap();
        let start = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap() - Duration::HOUR;
        let batch = |queue_id, from: i64, to: i64| Batch {
            device,
            queue_id,
            records: (from..=to)
                .map(|n| (n, vec![row(start + Duration::minutes(n), n as f64)]))
                .collect(),
        };
        assert_eq!(store(conn, &[batch(7, 1, 3)], 30).await.unwrap(), 3);
        // Sent again after a lost acknowledgement, with one more.
        let again = [batch(7, 1, 3), batch(7, 2, 4)];
        assert_eq!(store(conn, &again, 30).await.unwrap(), 1);
        // A queue that starts over is not taken for the old one.
        let mut fresh = batch(8, 1, 1);
        fresh.records[0].1[0].at = start;
        assert_eq!(store(conn, &[fresh], 30).await.unwrap(), 1);

        let rows = history(&mut *conn, device, &[Metric::Cpu], start, false)
            .await
            .unwrap();
        assert_eq!(rows.len(), 5);
        assert_eq!((rows[4].average, rows[4].maximum), (4.0, Some(5.0)));
        let hours = history(&mut *conn, device, &[Metric::Cpu], start, true)
            .await
            .unwrap();
        assert!(hours.len() <= 2);
        assert!(hours.iter().all(|r| r.at.minute() == 0));
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn the_last_volumes_are_kept(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        keep_partitions(conn, 30).await.unwrap();
        assert!(last_volumes(&mut *conn, device).await.unwrap().is_empty());
        let start = OffsetDateTime::now_utc().replace_nanosecond(0).unwrap() - Duration::HOUR;
        let batch = |n: i64, used: f64, total: f64| Batch {
            device,
            queue_id: 1,
            records: vec![(
                n,
                [(Metric::VolumeUsed, used), (Metric::VolumeTotal, total)]
                    .map(|(metric, average)| Row {
                        metric,
                        label: "C:".into(),
                        maximum: None,
                        ..row(start + Duration::minutes(n), average)
                    })
                    .to_vec(),
            )],
        };
        for (n, used, total, kept) in [
            (1, 10.0, 100.0, (10, 100)),
            // Too soon after that, unless a volume is larger now.
            (2, 20.0, 100.0, (10, 100)),
            (3, 30.0, 200.0, (30, 200)),
            (9, 40.0, 200.0, (40, 200)),
            // Delivered late.
            (4, 50.0, 300.0, (40, 200)),
        ] {
            store(conn, &[batch(n, used, total)], 30).await.unwrap();
            let last = last_volumes(&mut *conn, device).await.unwrap();
            assert_eq!((last[0].used_bytes, last[0].total_bytes), kept, "{n}");
        }
        let (total, free): (i64, i64) =
            sqlx::query_as("select total_bytes, free_bytes from rmm_device_storage")
                .fetch_one(&mut *conn)
                .await
                .unwrap();
        assert_eq!((total, free), (200, 160));
    }

    #[sqlx::test(migrator = "crate::MIGRATOR")]
    async fn partitions_come_and_go(pool: PgPool) {
        let conn: &mut PgConnection = &mut pool.acquire().await.unwrap();
        let (made, dropped) = keep_partitions(conn, 30).await.unwrap();
        assert_eq!((made, dropped), (10, 0));
        assert_eq!(keep_partitions(conn, 30).await.unwrap(), (0, 0));
        let tomorrow = OffsetDateTime::now_utc() + Duration::DAY;
        let name = format!("{PARTITION}{}", tomorrow.date().format(NAMED).unwrap());
        let there: bool = sqlx::query_scalar("select to_regclass($1) is not null")
            .bind(name)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert!(there);

        // A shorter retention drops what is older; rows for then are taken
        // and not kept.
        let (acme, hq) = site(conn, "Acme", "HQ").await;
        let device = enroll(conn, acme, hq, 1, &facts("a")).await;
        assert_eq!(keep_partitions(conn, 3).await.unwrap(), (0, 5));
        let now = OffsetDateTime::now_utc();
        let batch = Batch {
            device,
            queue_id: 1,
            records: vec![
                (1, vec![row(now - Duration::days(5), 1.0)]),
                (2, vec![row(now + Duration::days(400), 2.0)]),
                (3, vec![row(now, 3.0)]),
            ],
        };
        assert_eq!(store(conn, &[batch], 3).await.unwrap(), 1);
    }
}
