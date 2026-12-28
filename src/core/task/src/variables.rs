// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

use std::collections::BTreeMap;

/// Variables every task has. Rows cannot set them.
pub const BUILT_IN: [&str; 13] = [
    "exit_code",
    "output",
    "now",
    "device_id",
    "device_name",
    "device_friendly_name",
    "device_os",
    "device_os_version",
    "device_architecture",
    "device_type",
    "device_last_restart",
    "company",
    "site",
];

/// The longest value of a variable: longer ones do not fit an environment
/// variable on Windows.
pub const MAX_VALUE_BYTES: usize = 30_000;

const MAX_NAME_BYTES: usize = 64;

/// Whether a parameter or variable may be called this.
pub fn is_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES
        && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// What a script finds a variable under.
pub fn environment_name(name: &str) -> String {
    format!("OUTPOST_{}", name.to_ascii_uppercase())
}

/// The start of `text` that fits `max` bytes.
pub fn shorten(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max)]
}

/// Variables and their values. Names are the same in capitals and small
/// letters, as they are to scripts.
#[derive(Debug, Clone, Default)]
pub struct Variables(BTreeMap<String, String>);

impl Variables {
    /// The value; empty for one that was never set.
    pub fn get(&self, name: &str) -> &str {
        self.0
            .get(&name.to_ascii_lowercase())
            .map_or("", String::as_str)
    }

    pub fn set(&mut self, name: &str, value: &str) {
        let value = shorten(value, MAX_VALUE_BYTES).replace('\0', "");
        self.0.insert(name.to_ascii_lowercase(), value);
    }

    /// As a script gets them.
    pub fn environment(&self) -> Vec<(String, String)> {
        self.0
            .iter()
            .map(|(name, value)| (environment_name(name), value.clone()))
            .collect()
    }

    /// `text` with every `@name@` replaced by the variable's value.
    pub fn expand(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some((before, name, after)) = next_reference(rest) {
            out.push_str(before);
            out.push_str(self.get(name));
            rest = after;
        }
        out.push_str(rest);
        out
    }
}

/// The first `@name@`: what is before it, the name, and what follows.
fn next_reference(text: &str) -> Option<(&str, &str, &str)> {
    let mut from = 0;
    loop {
        let at = from + text[from..].find('@')?;
        let after = &text[at + 1..];
        let end = after.find('@')?;
        if is_name(&after[..end]) {
            return Some((&text[..at], &after[..end], &after[end + 1..]));
        }
        from = at + 1;
    }
}

/// The names of the variables a value field refers to.
pub fn references(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text;
    std::iter::from_fn(move || {
        let (_, name, after) = next_reference(rest)?;
        rest = after;
        Some(name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_are_replaced_and_other_signs_left_alone() {
        let mut v = Variables::default();
        v.set("Free_GB", "7");
        v.set("nested", "@free_gb@");
        for (text, want) in [
            ("@free_gb@ left", "7 left"),
            ("@FREE_GB@@free_gb@", "77"),
            // What a value says is not looked at again.
            ("@nested@", "@free_gb@"),
            ("a@example.com", "a@example.com"),
            ("a@example.com, @free_gb@", "a@example.com, 7"),
            ("@@", "@@"),
            ("[@unset@]", "[]"),
        ] {
            assert_eq!(v.expand(text), want, "{text}");
        }
        assert_eq!(references("@a@ b@c @d@").collect::<Vec<_>>(), ["a", "d"]);
        assert!(!is_name("1a") && !is_name("") && !is_name("a-b") && is_name("_a1"));
    }

    #[test]
    fn values_fit_the_environment() {
        let mut v = Variables::default();
        v.set("a", &"\u{e9}".repeat(MAX_VALUE_BYTES));
        assert_eq!(v.get("a").len(), MAX_VALUE_BYTES);
        v.set("a", "x\0y");
        assert_eq!(v.environment(), [("OUTPOST_A".into(), "xy".into())]);
    }
}
