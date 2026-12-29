// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! The link that opens the viewer: `outpost://session?server=…&ticket=…`.

/// What a link says.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    /// The server's name, with its port unless that is 443.
    pub server: String,
    pub ticket: String,
}

/// Undoes the percent encoding of a value.
fn decoded(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.bytes();
    while let Some(b) = rest.next() {
        if b == b'%' {
            let digits = [rest.next()?, rest.next()?];
            let digits = std::str::from_utf8(&digits).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
        } else {
            bytes.push(b);
        }
    }
    String::from_utf8(bytes).ok()
}

impl Link {
    /// Reads a link. Anybody can make one, so nothing in it is taken for
    /// more than it can be: a server's name, and a ticket for it.
    pub fn parse(link: &str) -> Option<Self> {
        let scheme = link.get(..10)?;
        if !scheme.eq_ignore_ascii_case("outpost://") {
            return None;
        }
        let (place, query) = link[10..].split_once('?')?;
        if place.trim_end_matches('/') != "session" {
            return None;
        }
        let value = |name: &str| {
            query
                .split('&')
                .filter_map(|p| p.split_once('='))
                .find(|(n, _)| *n == name)
                .and_then(|(_, v)| decoded(v))
        };
        let (server, ticket) = (value("server")?, value("ticket")?);
        let named = |b: u8| b.is_ascii_alphanumeric() || b".-:[]".contains(&b);
        let good = (1..=255).contains(&server.len())
            && server.bytes().all(named)
            && (1..=128).contains(&ticket.len())
            && ticket
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        good.then_some(Self { server, ticket })
    }

    /// Always encrypted, whatever the link says. A debug build speaks to this
    /// machine as `just dev` serves it.
    pub fn server_url(&self) -> String {
        let host = self.server.split(':').next().unwrap_or_default();
        let local = cfg!(debug_assertions) && (host == "localhost" || host == "127.0.0.1");
        let scheme = if local { "http" } else { "https" };
        format!("{scheme}://{}", self.server)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_link_is_read_with_care() {
        let link = Link::parse("outpost://session?server=o.example.com&ticket=ab-C_1").unwrap();
        assert_eq!(link.server_url(), "https://o.example.com");
        assert_eq!(link.ticket, "ab-C_1");
        // As browsers and Windows may hand it over.
        let link = Link::parse("OUTPOST://session/?ticket=t&server=%5B::1%5D:8443").unwrap();
        assert_eq!(link.server_url(), "https://[::1]:8443");
        for bad in [
            "https://session?server=a&ticket=b",
            "outpost://other?server=a&ticket=b",
            "outpost://session?server=a",
            "outpost://session?server=a/b&ticket=c",
            "outpost://session?server=user@a&ticket=c",
            "outpost://session?server=a&ticket=c%20--record",
            "outpost://session?server=a%2&ticket=c",
            "outpost:/é",
            "",
        ] {
            assert!(Link::parse(bad).is_none(), "{bad}");
        }
    }
}
