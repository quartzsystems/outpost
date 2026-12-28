// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! Compares what the server stored with what the devices measured.

use std::ops::Range;

use crate::{Outcome, admin::Admin, device};

/// Requests at once.
const READERS: usize = 16;

/// What a device measured: its number, and in which minutes since 1970.
pub struct Measured {
    pub id: String,
    pub n: u32,
    pub minutes: Range<i64>,
}

impl Measured {
    pub fn rows(&self) -> usize {
        // Seven of the machine and two of each volume.
        self.minutes.clone().count() * (7 + 2 * device::VOLUMES.len())
    }

    /// By metric, kind of series and label: the value in a minute.
    fn expected(&self, minute: i64) -> Vec<(&'static str, &'static str, &'static str, f64)> {
        let [cpu, memory, swap, sent, received] = device::values(self.n, minute);
        let mut all = vec![
            ("cpu", "average", "", cpu),
            ("cpu", "maximum", "", cpu + 1.0),
            ("memory", "used", "", memory),
            ("memory", "maximum", "", memory + 1.0),
            ("memory", "total", "", device::MEMORY as f64),
            ("swap", "used", "", swap),
            ("swap", "total", "", device::SWAP as f64),
            ("network", "sent", "", sent),
            ("network", "received", "", received),
        ];
        for (i, (name, total)) in device::VOLUMES.into_iter().enumerate() {
            all.push(("disk", "used", name, device::volume_used(self.n, i) as f64));
            all.push(("disk", "total", name, total as f64));
        }
        all
    }

    /// The first difference, if there is one.
    fn difference(&self, admin: &Admin) -> Outcome<Option<String>> {
        let every: Vec<_> = self
            .minutes
            .clone()
            .map(|m| (m, self.expected(m)))
            .collect();
        for metric in ["cpu", "memory", "swap", "network", "disk"] {
            let path = format!("/rmm/devices/{}/metrics?metric={metric}&range=1h", self.id);
            let mut history = admin.get(&path)?;
            let mut stored = Vec::new();
            for series in history["series"].as_array_mut().ok_or("no series")? {
                let points = series["points"].take();
                for p in points.as_array().ok_or("no points")? {
                    stored.push((
                        p["at"].as_i64().unwrap_or(0) / 60,
                        series["kind"].as_str().unwrap_or_default().to_owned(),
                        series["label"].as_str().unwrap_or_default().to_owned(),
                        p["value"].as_f64().unwrap_or(-1.0),
                    ));
                }
            }
            let mut expected: Vec<_> = every
                .iter()
                .flat_map(|(m, all)| all.iter().map(move |e| (*m, e)))
                .filter(|(_, e)| e.0 == metric)
                .map(|(m, e)| (m, e.1.to_owned(), e.2.to_owned(), e.3))
                .collect();
            if stored.len() != expected.len() {
                let (have, want) = (stored.len(), expected.len());
                return Ok(Some(format!("{metric}: {have} values, not {want}")));
            }
            let order = |a: &(i64, String, String, f64), b: &(i64, String, String, f64)| {
                (a.0, &a.1, &a.2).cmp(&(b.0, &b.1, &b.2))
            };
            stored.sort_by(order);
            expected.sort_by(order);
            for (have, want) in stored.iter().zip(&expected) {
                let same = (&have.0, &have.1, &have.2) == (&want.0, &want.1, &want.2);
                if !same || (have.3 - want.3).abs() > want.3.abs() * 1e-9 {
                    return Ok(Some(format!("{metric}: {have:?}, not {want:?}")));
                }
            }
        }
        Ok(None)
    }
}

/// What is wrong, one line for each device with a difference.
pub fn differences(admin: &Admin, devices: &[Measured]) -> Vec<String> {
    let share = devices.len().div_ceil(READERS).max(1);
    std::thread::scope(|scope| {
        let readers: Vec<_> = devices
            .chunks(share)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|d| match d.difference(admin) {
                            Ok(difference) => difference,
                            Err(e) => Some(e.to_string()),
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        readers
            .into_iter()
            .flat_map(|r| r.join().unwrap_or_else(|_| vec!["a reader failed".into()]))
            .collect()
    })
}
