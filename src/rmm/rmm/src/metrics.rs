// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What devices measured: taking in their minutes, keeping them for as long
//! as the settings say, and the history the charts show.

use std::time::Duration;

use axum::extract::State;
use db::metrics::{Batch, Metric, Row};
use http::{
    ApiError, ApiResult, CurrentSession, Problem,
    agents::Peer,
    extract::{Path, Query},
};
use model::{AgentKind, OffsetDateTime};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::mpsc,
    time::{Instant, MissedTickBehavior, interval, timeout_at},
};
use utoipa::{IntoParams, ToSchema};
use wire::{Acknowledge, Minute, Queue, Records, record};

use crate::{Rmm, devices::readable};

/// Batches that wait to be written. When there are more, devices send theirs
/// again later.
const WAITING: usize = 4096;
/// Batches are gathered for this long, and at most this many.
const GATHER: Duration = Duration::from_secs(1);
const AT_ONCE: usize = 2000;
/// Partitions are looked after this often, and sooner after a failure.
const KEEP_EVERY: Duration = Duration::from_secs(60 * 60);
const KEEP_AGAIN: Duration = Duration::from_secs(10);

/// The way to the one task that writes minutes.
pub type Minutes = mpsc::Sender<Batch>;

pub fn channel() -> (Minutes, mpsc::Receiver<Batch>) {
    mpsc::channel(WAITING)
}

/// The rows of one minute. What a device sends is not trusted to be sane.
fn rows(peer: Peer, m: Minute) -> Vec<Row> {
    let Some(at) =
        m.at.checked_mul(1000)
            .and_then(|ms| peer.time(ms))
            // To the minute, also when the clock was corrected.
            .and_then(|t| {
                OffsetDateTime::from_unix_timestamp(t.unix_timestamp().div_euclid(60) * 60).ok()
            })
    else {
        return Vec::new();
    };
    let mut rows = Vec::with_capacity(7 + 2 * m.volumes.len());
    let mut add = |metric, label: &str, average: f64, maximum: Option<f64>| {
        if average.is_finite() && maximum.is_none_or(f64::is_finite) {
            rows.push(Row {
                at,
                metric,
                label: label.to_owned(),
                average,
                maximum,
            });
        }
    };
    #[allow(clippy::cast_precision_loss)]
    let float = |n: u64| n as f64;
    add(Metric::Cpu, "", m.cpu_percent, Some(m.cpu_percent_max));
    add(
        Metric::MemoryUsed,
        "",
        m.memory_used,
        Some(m.memory_used_max),
    );
    add(Metric::MemoryTotal, "", float(m.memory_total), None);
    add(Metric::SwapUsed, "", m.swap_used, None);
    add(Metric::SwapTotal, "", float(m.swap_total), None);
    add(Metric::Sent, "", m.sent, None);
    add(Metric::Received, "", m.received, None);
    for v in &m.volumes {
        let name = clean(&v.name);
        if !name.is_empty() {
            add(Metric::VolumeUsed, &name, float(v.used), None);
            add(Metric::VolumeTotal, &name, float(v.total), None);
        }
    }
    rows
}

/// Text the database takes, and no more than a name needs.
pub(crate) fn clean(text: &str) -> String {
    clean_to(text, 200)
}

pub(crate) fn clean_to(text: &str, most: usize) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect::<String>()
        .trim()
        .to_owned()
}

impl Rmm {
    /// Hands minutes to the writer, which acknowledges them once stored.
    pub(crate) fn take_minutes(&self, peer: Peer, records: Records) {
        let batch = Batch {
            device: peer.device,
            queue_id: records.queue_id.cast_signed(),
            records: records
                .records
                .into_iter()
                .filter_map(|r| {
                    let rows = match r.body {
                        Some(record::Body::Minute(m)) => rows(peer, m),
                        _ => Vec::new(),
                    };
                    Some((i64::try_from(r.sequence).ok()?, rows))
                })
                .collect(),
        };
        // Full: not acknowledged, so it comes again.
        if !batch.records.is_empty() && self.minutes.try_send(batch).is_err() {
            tracing::warn!(device = %peer.device, "too busy to take a device's minutes");
        }
    }

    /// Writes what devices send, all of it that arrives within a second at
    /// once, and looks after the partitions. The only task that does either.
    pub(crate) async fn write_minutes(self, mut minutes: mpsc::Receiver<Batch>) {
        let mut days = self.keep_partitions().await;
        while days.is_none() {
            tokio::time::sleep(KEEP_AGAIN).await;
            days = self.keep_partitions().await;
        }
        let mut keep = interval(KEEP_EVERY);
        keep.set_missed_tick_behavior(MissedTickBehavior::Delay);
        keep.reset();
        let mut batches = Vec::new();
        loop {
            tokio::select! {
                () = self.retention_changed.notified() => {
                    days = self.keep_partitions().await.or(days);
                }
                _ = keep.tick() => {
                    let kept = self.keep_partitions().await;
                    if kept.is_none() {
                        keep.reset_after(KEEP_AGAIN);
                    }
                    days = kept.or(days);
                }
                n = minutes.recv_many(&mut batches, AT_ONCE) => {
                    if n == 0 {
                        return;
                    }
                    let until = Instant::now() + GATHER;
                    while batches.len() < AT_ONCE {
                        let room = AT_ONCE - batches.len();
                        match timeout_at(until, minutes.recv_many(&mut batches, room)).await {
                            Ok(n) if n > 0 => {}
                            _ => break,
                        }
                    }
                    self.store(&batches, days.unwrap_or(1)).await;
                    batches.clear();
                }
            }
        }
    }

    async fn store(&self, batches: &[Batch], days: u16) {
        if let Err(e) = self.store_together(batches, days).await {
            tracing::warn!(error = %e, devices = batches.len(), "storing minutes failed");
            // One of them may be the reason; the others need not wait for it.
            if batches.len() > 1 && e.is_refusal() {
                for batch in batches {
                    let alone = std::slice::from_ref(batch);
                    if let Err(e) = self.store_together(alone, days).await {
                        tracing::warn!(error = %e, device = %batch.device, "storing minutes failed");
                    }
                }
            }
        }
    }

    async fn store_together(&self, batches: &[Batch], days: u16) -> Result<(), db::Error> {
        let mut tx = self.pool.begin().await?;
        db::metrics::store(&mut tx, batches, days).await?;
        tx.commit().await?;
        for batch in batches {
            if let Some((last, _)) = batch.records.last() {
                self.agents.say(
                    batch.device,
                    AgentKind::Rmm,
                    Acknowledge {
                        queue: Queue::Minutes.into(),
                        queue_id: batch.queue_id.cast_unsigned(),
                        sequence: last.unsigned_abs(),
                    },
                );
            }
        }
        Ok(())
    }

    /// Makes and drops partitions. How many days are kept, or `None` if it
    /// failed.
    async fn keep_partitions(&self) -> Option<u16> {
        let kept = async {
            let days = db::settings::alerts(&self.pool).await?.history_days;
            let mut conn = self.pool.acquire().await?;
            let (made, dropped) = db::metrics::keep_partitions(&mut conn, days).await?;
            Ok::<_, db::Error>((days, made, dropped))
        };
        match kept.await {
            Ok((days, made, dropped)) => {
                if made + dropped > 0 {
                    tracing::info!(made, dropped, "looked after the metrics' partitions");
                }
                Some(days)
            }
            Err(e) => {
                tracing::error!(error = %e, "looking after the metrics' partitions failed");
                None
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MetricGroup {
    Cpu,
    Memory,
    Swap,
    Network,
    Disk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
pub enum MetricRange {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "24h")]
    Day,
    #[serde(rename = "7d")]
    Week,
    #[serde(rename = "30d")]
    Month,
}

impl MetricRange {
    fn length(self) -> time::Duration {
        match self {
            Self::Hour => time::Duration::HOUR,
            Self::Day => time::Duration::DAY,
            Self::Week => time::Duration::WEEK,
            Self::Month => time::Duration::days(30),
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HistoryQuery {
    #[param(inline)]
    metric: MetricGroup,
    #[param(inline)]
    range: MetricRange,
}

/// What a series shows of its metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SeriesKind {
    /// Percent.
    Average,
    /// The highest in each step, in the average's unit.
    Maximum,
    /// Bytes in use, on average.
    Used,
    /// Bytes there are.
    Total,
    /// Bytes per second.
    Sent,
    /// Bytes per second.
    Received,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MetricPoint {
    /// When the minute or hour began, in seconds since 1970.
    pub at: i64,
    pub value: f64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MetricSeries {
    pub kind: SeriesKind,
    /// The volume, for disks; otherwise empty.
    pub label: String,
    pub points: Vec<MetricPoint>,
}

/// A stretch of a device's history. Where nothing was measured there are no
/// points.
#[derive(Debug, Serialize, ToSchema)]
pub struct MetricHistory {
    /// In seconds since 1970, as is `to`.
    pub from: i64,
    pub to: i64,
    /// Seconds from one point to the next: a minute, or an hour for ranges
    /// beyond 24 hours.
    pub step: u32,
    pub series: Vec<MetricSeries>,
}

/// What a device measured over the last hour, 24 hours, 7 days or 30 days.
#[utoipa::path(
    get,
    path = "/rmm/devices/{id}/metrics",
    tag = "rmm",
    operation_id = "getDeviceMetrics",
    params(("id" = String, Path, description = "Device id or short id"), HistoryQuery),
    security(("session" = [])),
    responses(
        (status = OK, description = "The history", body = MetricHistory),
        (status = NOT_FOUND, description = "No such device",
            body = Problem, content_type = "application/problem+json"),
    )
)]
pub async fn history(
    State(rmm): State<Rmm>,
    current: CurrentSession,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult<axum::Json<MetricHistory>> {
    let mut conn = rmm.pool.acquire().await.map_err(ApiError::internal)?;
    let device = readable(&mut conn, &current, &id).await?;
    let metrics: &[(Metric, SeriesKind)] = match q.metric {
        MetricGroup::Cpu => &[(Metric::Cpu, SeriesKind::Average)],
        MetricGroup::Memory => &[
            (Metric::MemoryUsed, SeriesKind::Used),
            (Metric::MemoryTotal, SeriesKind::Total),
        ],
        MetricGroup::Swap => &[
            (Metric::SwapUsed, SeriesKind::Used),
            (Metric::SwapTotal, SeriesKind::Total),
        ],
        MetricGroup::Network => &[
            (Metric::Received, SeriesKind::Received),
            (Metric::Sent, SeriesKind::Sent),
        ],
        MetricGroup::Disk => &[
            (Metric::VolumeUsed, SeriesKind::Used),
            (Metric::VolumeTotal, SeriesKind::Total),
        ],
    };
    let wanted: Vec<Metric> = metrics.iter().map(|(m, _)| *m).collect();
    let to = OffsetDateTime::now_utc();
    let from = to - q.range.length();
    let hourly = matches!(q.range, MetricRange::Week | MetricRange::Month);
    let rows = db::metrics::history(&mut *conn, device.id, &wanted, from, hourly).await?;
    let mut series: Vec<MetricSeries> = Vec::new();
    let mut add = |kind, label: &str, at: OffsetDateTime, value| {
        let known = series
            .iter()
            .position(|s| s.kind == kind && s.label == label);
        let index = known.unwrap_or_else(|| {
            series.push(MetricSeries {
                kind,
                label: label.to_owned(),
                points: Vec::new(),
            });
            series.len() - 1
        });
        series[index].points.push(MetricPoint {
            at: at.unix_timestamp(),
            value,
        });
    };
    for row in rows {
        let Some((_, kind)) = metrics.iter().find(|(m, _)| *m == row.metric) else {
            continue;
        };
        add(*kind, &row.label, row.at, row.average);
        if let Some(maximum) = row.maximum {
            add(SeriesKind::Maximum, &row.label, row.at, maximum);
        }
    }
    Ok(axum::Json(MetricHistory {
        from: from.unix_timestamp(),
        to: to.unix_timestamp(),
        step: if hourly { 3600 } else { 60 },
        series,
    }))
}
