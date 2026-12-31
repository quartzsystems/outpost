// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The virtual machines on hypervisors, and which device each of them is.

use model::{CompanyId, DeviceId, Guest, LinkedDevice, OffsetDateTime};
use sqlx::{PgConnection, PgExecutor};

use crate::{Error, devices::stored};

/// Replaces what a hypervisor has. Call it in a transaction, and
/// [`rematch`] will be due once that is committed.
pub async fn replace(
    conn: &mut PgConnection,
    host: DeviceId,
    guests: &[Guest],
) -> Result<(), Error> {
    let rows: Vec<_> = guests
        .iter()
        .map(|g| {
            serde_json::json!({
                "kind": g.kind,
                "guest_id": g.id,
                "name": g.name,
                "state": g.state,
                "state_word": g.state_word,
                "processors": g.processors,
                "memory_bytes": g.memory_bytes,
                "memory_used_bytes": g.memory_used_bytes,
                "storage_bytes": g.storage_bytes,
                "started_at": g.started_at.map(OffsetDateTime::unix_timestamp),
                "os": g.os,
                "uuid_key": g.uuid_key,
                "mac_addresses": g.mac_addresses,
            })
        })
        .collect();
    let rows = serde_json::Value::Array(rows);
    sqlx::query!(
        "delete from rmm_guests g
         where g.host_id = $1
           and not exists (select 1 from jsonb_to_recordset($2) r (kind text, guest_id text)
                           where r.kind = g.kind and r.guest_id = g.guest_id)",
        host.as_uuid(),
        rows,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "insert into rmm_guests
           (host_id, kind, guest_id, name, state, state_word, processors, memory_bytes,
            memory_used_bytes, storage_bytes, started_at, os, uuid_key, mac_addresses)
         select distinct on (r.kind, r.guest_id)
                $1, r.kind, r.guest_id, r.name, r.state, r.state_word, r.processors,
                r.memory_bytes, r.memory_used_bytes, r.storage_bytes, to_timestamp(r.started_at),
                r.os, r.uuid_key,
                array(select jsonb_array_elements_text(r.mac_addresses))
         from jsonb_to_recordset($2) r
              (kind text, guest_id text, name text, state text, state_word text,
               processors integer, memory_bytes bigint, memory_used_bytes bigint,
               storage_bytes bigint, started_at double precision, os text, uuid_key text,
               mac_addresses jsonb)
         on conflict (host_id, kind, guest_id) do update set
            name = excluded.name, state = excluded.state, state_word = excluded.state_word,
            processors = excluded.processors, memory_bytes = excluded.memory_bytes,
            memory_used_bytes = excluded.memory_used_bytes,
            storage_bytes = excluded.storage_bytes, started_at = excluded.started_at,
            os = excluded.os, uuid_key = excluded.uuid_key,
            mac_addresses = excluded.mac_addresses",
        host.as_uuid(),
        rows,
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "insert into rmm_guest_reports (host_id) values ($1)
         on conflict (host_id) do update set reported_at = now()",
        host.as_uuid(),
    )
    .execute(&mut *conn)
    .await?;
    due(conn).await
}

async fn due(conn: &mut PgConnection) -> Result<(), Error> {
    sqlx::query!("insert into rmm_guest_work default values")
        .execute(conn)
        .await?;
    Ok(())
}

/// Forgets what a device had that is no hypervisor any more. Whether there
/// was anything. Call it in a transaction.
pub async fn forget(conn: &mut PgConnection, host: DeviceId) -> Result<bool, Error> {
    let was = sqlx::query!(
        "delete from rmm_guest_reports where host_id = $1",
        host.as_uuid()
    )
    .execute(&mut *conn)
    .await?
    .rows_affected()
        > 0;
    if was {
        sqlx::query!("delete from rmm_guests where host_id = $1", host.as_uuid())
            .execute(&mut *conn)
            .await?;
    }
    Ok(was)
}

/// A hypervisor's virtual machines by name, each with the device that it is,
/// and when it last said so; `None` until it has.
pub async fn list(
    conn: &mut PgConnection,
    host: DeviceId,
) -> Result<(Vec<(Guest, Option<DeviceId>)>, Option<OffsetDateTime>), Error> {
    let reported_at = sqlx::query_scalar!(
        "select reported_at from rmm_guest_reports where host_id = $1",
        host.as_uuid()
    )
    .fetch_optional(&mut *conn)
    .await?;
    let guests = sqlx::query!(
        "select kind, guest_id, name, state, state_word, processors, memory_bytes,
                memory_used_bytes, storage_bytes, started_at, os, uuid_key, mac_addresses,
                device_id
         from rmm_guests where host_id = $1 order by lower(name), kind, guest_id",
        host.as_uuid()
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|r| {
        let guest = Guest {
            kind: stored(&r.kind)?,
            id: r.guest_id,
            name: r.name,
            state: stored(&r.state)?,
            state_word: r.state_word,
            processors: r.processors,
            memory_bytes: r.memory_bytes,
            memory_used_bytes: r.memory_used_bytes,
            storage_bytes: r.storage_bytes,
            started_at: r.started_at,
            os: r.os,
            uuid_key: r.uuid_key,
            mac_addresses: r.mac_addresses,
        };
        Ok((guest, r.device_id.map(DeviceId::from_uuid)))
    })
    .collect::<Result<_, Error>>()?;
    Ok((guests, reported_at))
}

/// The hypervisor that a device is a virtual machine on, if that is known.
pub async fn host_of<'e>(
    ex: impl PgExecutor<'e>,
    device: DeviceId,
) -> Result<Option<LinkedDevice>, Error> {
    Ok(sqlx::query!(
        "select h.id, h.short_id, h.company_id, h.name
         from rmm_guests g join rmm_devices h on h.id = g.host_id
         where g.device_id = $1 and h.archived_at is null",
        device.as_uuid()
    )
    .fetch_optional(ex)
    .await?
    .map(|r| LinkedDevice {
        id: DeviceId::from_uuid(r.id),
        short_id: r.short_id,
        company: CompanyId::from_uuid(r.company_id),
        name: r.name,
    }))
}

/// Whether the matches may have changed since the last call. Call it in the
/// transaction that then calls [`rematch`].
pub async fn take_work<'e>(ex: impl PgExecutor<'e>) -> Result<bool, Error> {
    let done = sqlx::query!("delete from rmm_guest_work")
        .execute(ex)
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Works out which device each virtual machine is, of all of them, and
/// returns the devices for which that is another answer than before: both
/// hypervisors and virtual machines.
///
/// One is the device with its system UUID, or else the only device with one
/// of its hardware addresses. Several devices with one UUID are copies of
/// each other, and none of them is anything until that is put right. Where
/// several virtual machines could be a device, as while one moves between
/// hypervisors or has a replica, it is the one that runs, and of several the
/// one that came to its hypervisor last.
pub async fn rematch(conn: &mut PgConnection) -> Result<Vec<(DeviceId, CompanyId)>, Error> {
    Ok(sqlx::query!(
        r#"with guest as materialized (
             select g.* from rmm_guests g
             join rmm_devices h on h.id = g.host_id
             where h.archived_at is null
           ), device as materialized (
             select d.id, h.uuid_key, string_to_array(lower(h.mac_addresses), ' ') as macs,
                    h.uuid_key <> '' and count(*) over (partition by h.uuid_key) > 1 as cloned
             from rmm_devices d
             join rmm_device_hardware h on h.device_id = d.id
             where d.archived_at is null and exists (select 1 from guest)
           ), by_uuid as materialized (
             select g.host_id, g.kind, g.guest_id, d.id as device_id, d.cloned,
                    g.mac_addresses && d.macs as same_mac
             from guest g
             join device d on d.uuid_key = g.uuid_key and d.id <> g.host_id
             where g.uuid_key <> ''
           ), mac as (
             select d.id, d.cloned, m.mac from device d cross join lateral unnest(d.macs) m (mac)
           ), by_mac as (
             select g.host_id, g.kind, g.guest_id, min(m.id::text)::uuid as device_id,
                    bool_or(m.cloned) as cloned
             from guest g
             cross join lateral unnest(g.mac_addresses) a (mac)
             join mac m on m.mac = a.mac and m.id <> g.host_id
             where not exists (select 1 from by_uuid u
                               where (u.host_id, u.kind, u.guest_id)
                                     = (g.host_id, g.kind, g.guest_id))
             group by g.host_id, g.kind, g.guest_id
             having count(distinct m.id) = 1
           ), candidate as (
             select host_id, kind, guest_id, device_id, 0 as rank, same_mac
             from by_uuid where not cloned
             union all
             select host_id, kind, guest_id, device_id, 1, true from by_mac where not cloned
           ), best as (
             select distinct on (c.device_id) c.device_id, c.host_id, c.kind, c.guest_id
             from candidate c
             join guest g on (g.host_id, g.kind, g.guest_id) = (c.host_id, c.kind, c.guest_id)
             order by c.device_id, c.rank, (g.state = 'running') desc, c.same_mac desc,
                      g.first_seen_at desc, c.host_id, c.kind, c.guest_id
           ), change as materialized (
             select g.host_id, g.kind, g.guest_id, g.device_id as before, b.device_id as after
             from rmm_guests g
             left join best b on (b.host_id, b.kind, b.guest_id)
                                 = (g.host_id, g.kind, g.guest_id)
             where g.device_id is distinct from b.device_id
           ), done as (
             update rmm_guests g set device_id = c.after from change c
             where (g.host_id, g.kind, g.guest_id) = (c.host_id, c.kind, c.guest_id)
           )
           select distinct d.id, d.company_id
           from change c cross join lateral (values (c.host_id), (c.before), (c.after)) t (id)
           join rmm_devices d on d.id = t.id"#
    )
    .fetch_all(conn)
    .await?
    .into_iter()
    .map(|r| {
        (
            DeviceId::from_uuid(r.id),
            CompanyId::from_uuid(r.company_id),
        )
    })
    .collect())
}

#[cfg(test)]
mod tests;
