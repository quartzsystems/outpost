// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The virtual machines on a hypervisor.

use std::{fmt, str::FromStr};

use time::OffsetDateTime;
use uuid::Uuid;

use crate::{CompanyId, DeviceId, ValidationError, device::text_enum};

text_enum!(
    GuestKind("kind") {
        VirtualMachine = "virtual_machine",
        /// Shares its host's kernel.
        Container = "container",
    }
);
text_enum!(
    GuestState("state") {
        Running = "running",
        Stopped = "stopped",
        Paused = "paused",
        /// Its memory is on a disk, for it to go on later.
        Saved = "saved",
        /// In the hypervisor's own word.
        Other = "other",
    }
);

/// A virtual machine as its hypervisor described it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guest {
    pub kind: GuestKind,
    /// The hypervisor's own id for it.
    pub id: String,
    pub name: String,
    pub state: GuestState,
    /// The hypervisor's word for [`GuestState::Other`].
    pub state_word: String,
    pub processors: i32,
    /// 0 where the hypervisor does not tell, like the storage.
    pub memory_bytes: i64,
    pub memory_used_bytes: Option<i64>,
    pub storage_bytes: i64,
    /// While it runs.
    pub started_at: Option<OffsetDateTime>,
    pub os: String,
    /// See [`uuid_key`].
    pub uuid_key: String,
    /// In lower case, with colons.
    pub mac_addresses: Vec<String>,
}

/// The device that a virtual machine is, or the hypervisor that one is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedDevice {
    pub id: DeviceId,
    pub short_id: i64,
    pub company: CompanyId,
    pub name: String,
}

/// What the system UUIDs of two reports are compared by; empty for none.
///
/// A firmware's table has the first three parts with their bytes turned
/// around, and not every system turns them back. So a UUID and the same with
/// those turned around are one: this is the smaller of the two.
pub fn uuid_key(text: &str) -> String {
    /// What boards have whose maker left the number out.
    const NOBODY_S: [Uuid; 3] = [
        Uuid::nil(),
        Uuid::max(),
        uuid::uuid!("03000200-0400-0500-0006-000700080009"),
    ];
    let Ok(one) = Uuid::try_parse(text.trim()) else {
        return String::new();
    };
    let other = Uuid::from_bytes(one.to_bytes_le());
    if NOBODY_S.contains(&one) || NOBODY_S.contains(&other) {
        return String::new();
    }
    one.min(other).to_string()
}

/// A hardware address in lower case with colons; `None` for one that is none
/// or stands for nobody.
pub fn mac_address(text: &str) -> Option<String> {
    let digits: String = text
        .chars()
        .filter(|c| !matches!(c, ':' | '-' | '.' | ' '))
        .collect::<String>()
        .to_ascii_lowercase();
    if digits.len() != 12
        || !digits.bytes().all(|b| b.is_ascii_hexdigit())
        || digits.bytes().all(|b| b == b'0')
        || digits.bytes().all(|b| b == b'f')
    {
        return None;
    }
    let pairs: Vec<&str> = (0..6)
        .filter_map(|i| digits.get(i * 2..i * 2 + 2))
        .collect();
    Some(pairs.join(":"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uuid_is_the_same_in_either_byte_order() {
        let straight = "33221100-5544-7766-8899-aabbccddeeff";
        let turned = "00112233-4455-6677-8899-AABBCCDDEEFF";
        assert_eq!(uuid_key(straight), uuid_key(turned));
        assert_eq!(uuid_key(&format!("{{{turned}}}")), uuid_key(straight));
        assert_eq!(uuid_key(turned), turned.to_lowercase());
        assert_ne!(
            uuid_key(straight),
            uuid_key("33221100-5544-7766-8899-aabbccddeefe")
        );
        for none in [
            "",
            "Not Settable",
            "00000000-0000-0000-0000-000000000000",
            "FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF",
            "03000200-0400-0500-0006-000700080009",
            "00020003-0004-0005-0006-000700080009",
        ] {
            assert_eq!(uuid_key(none), "", "{none}");
        }
    }

    #[test]
    fn hardware_addresses_are_written_in_one_way() {
        for text in ["BC:24:11:0A:0b:0c", "BC-24-11-0a-0b-0c", "BC24110A0B0C"] {
            assert_eq!(mac_address(text).as_deref(), Some("bc:24:11:0a:0b:0c"));
        }
        for none in [
            "",
            "000000000000",
            "ff:ff:ff:ff:ff:ff",
            "bc:24:11",
            "nonsense!!!!",
        ] {
            assert_eq!(mac_address(none), None, "{none}");
        }
    }
}
