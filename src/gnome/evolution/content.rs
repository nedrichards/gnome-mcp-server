use std::borrow::Cow;

use anyhow::{bail, Result};
use gio::glib;
use ical_vcard::{Contentline, ParseError, Parser};
use jiff::{civil, tz::TimeZone, Timestamp};

pub(super) struct Component(Vec<Contentline>);

impl Component {
    /// Read the first matching top-level component from an EDS record.
    pub(super) fn parse(data: &str, kind: &str) -> Result<Self> {
        let mut stack = Vec::new();
        let mut selected_depth = None;
        let mut properties = Vec::new();

        for line in Parser::new(data.as_bytes()) {
            let line = match line {
                Ok(line) => line,
                // EDS records can contain a blank or malformed property line.
                Err(ParseError::InvalidContentline(_)) => continue,
                Err(error) => return Err(error.into()),
            };
            let value = line.value();
            if line.name().eq_ignore_ascii_case("BEGIN") {
                let top_level = stack.is_empty()
                    || (stack.len() == 1 && stack[0] == "VCALENDAR" && kind != "VCARD");
                stack.push(value.to_ascii_uppercase());
                if top_level && value.eq_ignore_ascii_case(kind) {
                    selected_depth = Some(stack.len());
                }
            } else if line.name().eq_ignore_ascii_case("END") {
                if !stack
                    .pop()
                    .is_some_and(|name| value.eq_ignore_ascii_case(&name))
                {
                    bail!("Mismatched iCalendar or vCard component");
                }
                if selected_depth == Some(stack.len() + 1) {
                    return Ok(Self(properties));
                }
            } else if selected_depth == Some(stack.len()) {
                properties.push(line);
            }
        }

        bail!("No complete {kind} component found")
    }

    fn matching<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Contentline> {
        self.0
            .iter()
            .filter(move |line| line.name().eq_ignore_ascii_case(name))
    }

    pub(super) fn text(&self, name: &str) -> Option<String> {
        let value = property_value(self.matching(name).next()?)?;
        (!value.is_empty()).then(|| split_text(&value, None).remove(0))
    }

    pub(super) fn texts(&self, name: &str) -> Vec<String> {
        self.matching(name)
            .filter_map(property_value)
            .flat_map(|value| split_text(&value, None))
            .filter(|value| !value.is_empty())
            .collect()
    }

    pub(super) fn list(&self, name: &str) -> Vec<String> {
        self.matching(name)
            .filter_map(property_value)
            .flat_map(|value| split_text(&value, Some(',')))
            .filter(|value| !value.is_empty())
            .collect()
    }

    pub(super) fn structured<'a>(&'a self, name: &'a str) -> impl Iterator<Item = String> + 'a {
        self.matching(name)
            .filter_map(property_value)
            .filter(|value| !value.is_empty())
            .map(|value| split_text(&value, Some(';')).join(";"))
    }

    pub(super) fn number(&self, name: &str) -> Option<u32> {
        self.matching(name)
            .next()?
            .value()
            .parse::<i64>()
            .ok()
            .map(|number| number as u32)
    }

    pub(super) fn timestamp(&self, name: &str) -> Option<Timestamp> {
        let line = self.matching(name).next()?;
        if parameter(line, "VALUE").is_some_and(|value| value.eq_ignore_ascii_case("TEXT")) {
            return None;
        }

        let value = property_value(line)?;
        if let Ok(timestamp) = value.parse() {
            return Some(timestamp);
        }

        let datetime = match value.split_once(['T', 't']) {
            Some((_, time)) if time.contains(['+', '-', 'Z', 'z']) => return None,
            Some(_) => value.parse::<civil::DateTime>().ok()?,
            None => value.parse::<civil::Date>().ok()?.at(0, 0, 0, 0),
        };

        // Floating and date-only values have historically been exposed in UTC.
        let timezone = match parameter(line, "TZID") {
            Some(tzid) => TimeZone::get(tzid).ok()?,
            None => TimeZone::UTC,
        };
        timezone.to_ambiguous_timestamp(datetime).compatible().ok()
    }
}

// vCard 2.1 can use bare TYPE parameters and soft line breaks in encoded text.
// Normalize those before handing the record to the content-line parser.
pub(super) fn normalize_legacy_vcard(data: &str) -> Cow<'_, str> {
    if !data
        .lines()
        .any(|line| line.eq_ignore_ascii_case("VERSION:2.1"))
    {
        return Cow::Borrowed(data);
    }

    let mut normalized = String::with_capacity(data.len());
    let mut lines = data.lines();
    while let Some(line) = lines.next() {
        if let Some((header, mut value)) = line
            .split_once(':')
            .filter(|(header, _)| !header.starts_with([' ', '\t']) && !header.contains('"'))
        {
            let mut parts = header.split(';');
            normalized.push_str(parts.next().unwrap_or_default());
            let mut quoted_printable = false;
            for part in parts {
                normalized.push(';');
                if !part.contains('=') {
                    normalized.push_str("TYPE=");
                }
                normalized.push_str(part);
                quoted_printable |= part.eq_ignore_ascii_case("ENCODING=QUOTED-PRINTABLE");
            }
            normalized.push(':');
            if quoted_printable {
                while let Some(prefix) = value.strip_suffix('=') {
                    normalized.push_str(prefix);
                    value = lines.next().unwrap_or_default();
                }
            }
            normalized.push_str(value);
        } else {
            normalized.push_str(line);
        }
        normalized.push('\n');
    }
    Cow::Owned(normalized)
}

fn property_value(line: &Contentline) -> Option<Cow<'_, str>> {
    let value = line.value();
    let charset = parameter(line, "CHARSET");
    let encoding = parameter(line, "ENCODING").unwrap_or_default();
    let (bytes, charset) = if encoding.eq_ignore_ascii_case("QUOTED-PRINTABLE") {
        (
            quoted_printable::decode(value, quoted_printable::ParseMode::Robust).ok()?,
            charset.or(Some("ISO-8859-1")),
        )
    } else if encoding.eq_ignore_ascii_case("BASE64") || encoding.eq_ignore_ascii_case("B") {
        (glib::base64_decode(value), charset)
    } else {
        return Some(Cow::Borrowed(value));
    };

    if let Some((converted, _)) =
        charset.and_then(|charset| glib::convert(&bytes, "UTF-8", charset).ok())
    {
        return String::from_utf8(converted.to_vec()).ok().map(Cow::Owned);
    }
    String::from_utf8(bytes).ok().map(Cow::Owned)
}

fn parameter<'a>(line: &'a Contentline, name: &str) -> Option<&'a str> {
    let parameter = line
        .params()
        .iter()
        .find(|param| param.name().eq_ignore_ascii_case(name))?;
    parameter.values().first().map(AsRef::as_ref)
}

// A separator in an escaped sequence is text. Empty structured fields retain
// their position when joined back into EDS's semicolon-delimited output.
fn split_text(value: &str, separator: Option<char>) -> Vec<String> {
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            field.push(match chars.next() {
                Some('n' | 'N') => '\n',
                Some('t' | 'T') => '\t',
                Some('r' | 'R') => '\r',
                Some(escaped) => escaped,
                None => '\\',
            });
        } else if separator == Some(ch) {
            fields.push(std::mem::take(&mut field));
        } else {
            field.push(ch);
        }
    }
    fields.push(field);
    fields
}
