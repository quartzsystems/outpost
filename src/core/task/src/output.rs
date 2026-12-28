// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

//! What a script prints, on its way to the server.

const SET: &str = "::outpost set ";

/// Takes the lines `::outpost set name=value` out of a script's output.
#[derive(Debug, Default)]
pub struct Directives {
    /// The start of a line that may yet become one.
    held: String,
    /// The line so far is an ordinary one.
    passing: bool,
    /// What the lines set, in order.
    pub set: Vec<(String, String)>,
}

/// A longer line is not one of ours: its value would not fit.
const LONGEST_LINE: usize = SET.len() + crate::MAX_VALUE_BYTES + 100;

impl Directives {
    /// The next piece of output, without such lines.
    pub fn push(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for piece in text.split_inclusive('\n') {
            if self.passing {
                out.push_str(piece);
                self.passing = !piece.ends_with('\n');
                continue;
            }
            self.held.push_str(piece);
            if self.held.ends_with('\n') {
                out.push_str(&self.line());
            } else if !(self.held.starts_with(SET) || SET.starts_with(self.held.as_str()))
                || self.held.len() > LONGEST_LINE
            {
                out.push_str(&std::mem::take(&mut self.held));
                self.passing = true;
            }
        }
        out
    }

    /// What is left when the output ends.
    pub fn finish(&mut self) -> String {
        self.passing = false;
        self.line()
    }

    /// The held line, unless it sets something.
    fn line(&mut self) -> String {
        let line = std::mem::take(&mut self.held);
        match assignment(line.trim_end_matches(['\r', '\n'])) {
            Some((name, value)) => {
                self.set.push((name.to_owned(), value.to_owned()));
                String::new()
            }
            None => line,
        }
    }
}

fn assignment(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.strip_prefix(SET)?.split_once('=')?;
    let name = name.trim();
    crate::is_name(name).then_some((name, value))
}

/// The names a script sets, as far as its text says so.
pub(crate) fn names_set(script: &str) -> impl Iterator<Item = &str> {
    script.split(SET).skip(1).filter_map(|rest| {
        let end = rest.find('=')?;
        let name = rest[..end].trim();
        crate::is_name(name).then_some(name)
    })
}

/// Replaces secrets with `***`, wherever the pieces of the text are cut.
#[derive(Debug, Default)]
pub struct Mask {
    /// The longest first, so that one inside another does not leave a rest.
    secrets: Vec<String>,
    held: String,
}

const STARS: &str = "***";

impl Mask {
    pub fn new(secrets: impl IntoIterator<Item = String>) -> Self {
        let mut secrets: Vec<String> = secrets.into_iter().filter(|s| !s.is_empty()).collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        secrets.dedup();
        Self {
            secrets,
            held: String::new(),
        }
    }

    /// The next piece, without what may be the beginning of a secret: that
    /// comes with a later one.
    pub fn push(&mut self, text: &str) -> String {
        if self.secrets.is_empty() {
            return text.to_owned();
        }
        self.held.push_str(text);
        self.take(false)
    }

    pub fn finish(&mut self) -> String {
        self.take(true)
    }

    /// A text of its own.
    pub fn whole(&self, text: &str) -> String {
        let mut mask = Self {
            secrets: self.secrets.clone(),
            held: text.to_owned(),
        };
        mask.finish()
    }

    fn take(&mut self, last: bool) -> String {
        let mut out = String::with_capacity(self.held.len());
        let mut at = 0;
        while at < self.held.len() {
            let rest = &self.held[at..];
            // A longer one may still be coming where a shorter one is whole.
            if !last
                && self
                    .secrets
                    .iter()
                    .any(|s| s.len() > rest.len() && s.starts_with(rest))
            {
                break;
            }
            if let Some(secret) = self.secrets.iter().find(|s| rest.starts_with(s.as_str())) {
                out.push_str(STARS);
                at += secret.len();
            } else if let Some(c) = rest.chars().next() {
                out.push(c);
                at += c.len_utf8();
            }
        }
        self.held.drain(..at);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same text cut at every place, and into single characters.
    fn cuts(text: &str) -> Vec<Vec<&str>> {
        let mut all: Vec<Vec<&str>> = text
            .char_indices()
            .map(|(i, _)| vec![&text[..i], &text[i..]])
            .collect();
        all.push(
            text.char_indices()
                .map(|(i, c)| &text[i..i + c.len_utf8()])
                .collect(),
        );
        all
    }

    #[test]
    fn lines_that_set_a_variable_are_taken_out() {
        let text = "one\n::outpost set free_gb=12\r\n::outpost sets\n::outpost set 1x=2\n\
                    say ::outpost set a=b\n::outpost set last=a=b";
        for pieces in cuts(text) {
            let mut d = Directives::default();
            let mut out: String = pieces.iter().map(|p| d.push(p)).collect();
            out.push_str(&d.finish());
            assert_eq!(
                out,
                "one\n::outpost sets\n::outpost set 1x=2\nsay ::outpost set a=b\n"
            );
            assert_eq!(
                d.set,
                [
                    ("free_gb".into(), "12".into()),
                    ("last".into(), "a=b".into())
                ]
            );
        }
    }

    #[test]
    fn a_line_is_not_held_back_longer_than_needed() {
        let mut d = Directives::default();
        assert_eq!(d.push("50%"), "50%");
        assert_eq!(d.push("::outpost set a=1\n"), "::outpost set a=1\n");
        assert_eq!(d.push("::out"), "");
        assert_eq!(d.push("side"), "::outside");
    }

    #[test]
    fn secrets_are_masked_wherever_the_text_is_cut() {
        let text = "a hunter2 b hunter22 hunter hunter2hunter2 \u{e9} p\u{e9}ss";
        for pieces in cuts(text) {
            let mut m = Mask::new(["hunter2".into(), "hunter22".into(), "p\u{e9}ss".into()]);
            let mut out: String = pieces.iter().map(|p| m.push(p)).collect();
            out.push_str(&m.finish());
            assert_eq!(out, "a *** b *** hunter ****** \u{e9} ***");
        }
        let mut none = Mask::new([String::new()]);
        assert_eq!(none.push("a"), "a");
    }

    #[test]
    fn the_names_a_script_sets_are_found() {
        let script = "echo ::outpost set a=1\nWrite-Output \"::outpost set b_2=$x\"\necho '::outpost set $y=1'";
        assert_eq!(names_set(script).collect::<Vec<_>>(), ["a", "b_2"]);
    }
}
