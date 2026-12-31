// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a Communicator policy says: what the person at a device sees of
//! Outpost, and whether they are asked before somebody sees their screen.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{ValidationError, device::text_enum};

/// The longest name the tray icon goes by.
pub const MAX_TRAY_NAME_CHARS: usize = 60;
const MAX_CONTACT_CHARS: usize = 500;
/// The most links in the tray's menu.
pub const MAX_LINKS: usize = 5;
const MAX_LINK_LABEL_CHARS: usize = 60;
const MAX_URL_BYTES: usize = 2000;
const MAX_MESSAGE_CHARS: usize = 200;
/// How long the person is given to answer, in seconds.
pub const WAIT_RANGE: std::ops::RangeInclusive<u32> = 10..=120;

text_enum!(
    /// When the person at the device is asked before a session.
    AskPermission("ask") {
        Never = "never",
        /// Somebody is signed in, and the screen is not locked.
        SignedIn = "signed_in",
        Always = "always",
    }
);
text_enum!(
    /// What nobody answering means.
    Unanswered("unanswered") { Deny = "deny", Allow = "allow" }
);

/// Something in the tray's menu that the person's browser opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TrayLink {
    pub label: String,
    /// Starts with `https://`.
    pub url: String,
}

/// The icon in the tray, and what a click on it offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TraySettings {
    /// Whether there is an icon at all.
    pub show: bool,
    /// With `{company}` and `{device}` for the names of these.
    #[cfg_attr(feature = "openapi", schema(max_length = 60))]
    pub name: String,
    /// What the device is called, where it belongs, and whether it is
    /// connected.
    pub about: bool,
    /// Shows `contact_text`.
    pub contact: bool,
    /// Of any number of lines: at most 500 characters.
    pub contact_text: String,
    /// At most five.
    pub links: Vec<TrayLink>,
    /// Who has a session with the device.
    pub session_status: bool,
}

/// What a remote session asks and shows on the device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[cfg_attr(feature = "openapi", schema(as = RemoteSessionSettings))]
pub struct SessionSettings {
    pub ask: AskPermission,
    /// How long the person has to answer: 10 to 120.
    pub wait_seconds: u32,
    pub unanswered: Unanswered,
    /// Shown with the question: at most 200 characters.
    pub message: String,
    pub notify_start: bool,
    /// The technician's name, and not only "A technician".
    pub show_who: bool,
    /// A small bar that stays on the screen for the whole session.
    pub banner: bool,
    /// The person may end the session.
    pub may_end: bool,
    pub notify_end: bool,
}

/// What a Communicator policy says, stored as one JSON document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommunicatorSettings {
    /// Of the document's form.
    format: u32,
    pub tray: TraySettings,
    pub sessions: SessionSettings,
}

impl Default for TraySettings {
    fn default() -> Self {
        Self {
            show: false,
            name: "Outpost".into(),
            about: true,
            contact: false,
            contact_text: String::new(),
            links: Vec::new(),
            session_status: true,
        }
    }
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            ask: AskPermission::Never,
            wait_seconds: 30,
            unanswered: Unanswered::Deny,
            message: String::new(),
            notify_start: true,
            show_who: true,
            banner: true,
            may_end: false,
            notify_end: false,
        }
    }
}

fn wrong(field: &'static str, detail: impl Into<String>) -> ValidationError {
    ValidationError::new(field, detail.into())
}

/// One line, or none.
fn line(field: &'static str, value: &str, max: usize) -> Result<String, ValidationError> {
    let value = value.trim();
    if value.chars().count() > max || value.chars().any(char::is_control) {
        return Err(wrong(
            field,
            format!("must be one line of at most {max} characters"),
        ));
    }
    Ok(value.to_owned())
}

impl TrayLink {
    fn normalize(&self) -> Result<Self, ValidationError> {
        let label = line("links", &self.label, MAX_LINK_LABEL_CHARS)?;
        if label.is_empty() {
            return Err(wrong("links", "every link needs a label"));
        }
        let url = self.url.trim();
        let host = url.get(..8).filter(|s| s.eq_ignore_ascii_case("https://"));
        let host = host.and_then(|_| url[8..].split(['/', '?', '#']).next());
        // It ends up on a command line on some systems: nothing in it that is
        // not of an address.
        let fine = |c: char| !c.is_whitespace() && !c.is_control() && !"\"<>\\^`{|}".contains(c);
        let host_fine = host.is_some_and(|h| !h.is_empty() && !h.contains('@'));
        if url.len() > MAX_URL_BYTES || !host_fine || !url.chars().all(fine) {
            return Err(wrong("links", "must be https:// addresses"));
        }
        Ok(Self {
            label,
            url: format!("https://{}", &url[8..]),
        })
    }
}

impl TraySettings {
    fn normalize(self) -> Result<Self, ValidationError> {
        let name = line("name", &self.name, MAX_TRAY_NAME_CHARS)?;
        if name.is_empty() {
            return Err(wrong("tray", "the icon needs a name"));
        }
        let contact_text = self.contact_text.replace("\r\n", "\n").trim().to_owned();
        let odd = |c: char| c.is_control() && c != '\n';
        if contact_text.chars().count() > MAX_CONTACT_CHARS || contact_text.chars().any(odd) {
            return Err(wrong(
                "contact_text",
                format!("must be at most {MAX_CONTACT_CHARS} characters"),
            ));
        }
        if self.links.len() > MAX_LINKS {
            return Err(wrong("links", format!("must be at most {MAX_LINKS}")));
        }
        let links: Result<_, _> = self.links.iter().map(TrayLink::normalize).collect();
        Ok(Self {
            name,
            contact_text,
            links: links?,
            ..self
        })
    }

    /// The name with the company's and the device's in it.
    pub fn name_for(&self, company: &str, device: &str) -> String {
        // One after the other, so that a company called "{device}" stays so.
        let parts = self.name.split("{company}");
        let parts = parts.map(|p| p.replace("{device}", device));
        parts.collect::<Vec<_>>().join(company)
    }
}

impl SessionSettings {
    fn normalize(self) -> Result<Self, ValidationError> {
        if !WAIT_RANGE.contains(&self.wait_seconds) {
            return Err(wrong(
                "wait_seconds",
                format!("must be {} to {}", WAIT_RANGE.start(), WAIT_RANGE.end()),
            ));
        }
        Ok(Self {
            message: line("message", &self.message, MAX_MESSAGE_CHARS)?,
            ..self
        })
    }
}

impl CommunicatorSettings {
    pub const FORMAT: u32 = 1;

    /// Checks everything and puts it in its stored form.
    pub fn new(tray: TraySettings, sessions: SessionSettings) -> Result<Self, ValidationError> {
        Ok(Self {
            format: Self::FORMAT,
            tray: tray.normalize()?,
            sessions: sessions.normalize()?,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn linked(url: &str) -> Result<CommunicatorSettings, ValidationError> {
        let tray = TraySettings {
            links: vec![TrayLink {
                label: "Help".into(),
                url: url.into(),
            }],
            ..Default::default()
        };
        CommunicatorSettings::new(tray, SessionSettings::default())
    }

    #[test]
    fn links_lead_to_https_only() {
        let kept = linked(" HTTPS://help.example.com/a?b=c#d ").unwrap();
        assert_eq!(kept.tray.links[0].url, "https://help.example.com/a?b=c#d");
        for url in [
            "http://example.com",
            "https://",
            "https:///path",
            "https://me@example.com",
            "https://example.com/a b",
            "https://example.com/\"&calc",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ä",
            "",
        ] {
            assert!(linked(url).is_err(), "{url}");
        }
    }

    #[test]
    fn what_is_too_long_or_missing_is_refused() {
        let new = |tray, sessions| CommunicatorSettings::new(tray, sessions);
        let tray = TraySettings::default;
        let sessions = SessionSettings::default;
        assert!(new(tray(), sessions()).is_ok());
        for wrong in [
            TraySettings {
                name: " ".into(),
                ..tray()
            },
            TraySettings {
                name: "x".repeat(61),
                ..tray()
            },
            TraySettings {
                contact_text: "x".repeat(501),
                ..tray()
            },
            TraySettings {
                links: vec![
                    TrayLink {
                        label: "a".into(),
                        url: "https://a".into()
                    };
                    6
                ],
                ..tray()
            },
        ] {
            assert!(new(wrong, sessions()).is_err());
        }
        for wrong in [
            SessionSettings {
                wait_seconds: 9,
                ..sessions()
            },
            SessionSettings {
                wait_seconds: 121,
                ..sessions()
            },
            SessionSettings {
                message: "x".repeat(201),
                ..sessions()
            },
            SessionSettings {
                message: "a\nb".into(),
                ..sessions()
            },
        ] {
            assert!(new(tray(), wrong).is_err());
        }
        let lines = TraySettings {
            contact_text: "Phone\r\nMail\n".into(),
            ..tray()
        };
        assert_eq!(
            new(lines, sessions()).unwrap().tray.contact_text,
            "Phone\nMail"
        );
    }

    #[test]
    fn the_name_holds_the_names_of_company_and_device() {
        let tray = TraySettings {
            name: "{company} Help for {device}".into(),
            ..Default::default()
        };
        assert_eq!(tray.name_for("Acme", "PC-1"), "Acme Help for PC-1");
        assert_eq!(tray.name_for("{device}", "PC-1"), "{device} Help for PC-1");
    }
}
