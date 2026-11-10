use std::cmp::Ordering;
use std::collections::HashSet;

use jiff::{SignedDuration, Timestamp, civil, tz::TimeZone};
use regex::Regex;

use crate::deps::{has_open_blocker, resolved_ids};
use crate::display::entry_line;
use crate::entry::{EntryId, PRIORITY_MAX, PRIORITY_MIN};
use crate::error::Error;
use crate::schema::Entry;
use crate::scope::PathMatcher;
use crate::theming::{self, Role, Themed};

const NOTE_WIDTH: usize = 100;
const NO_LOCATION: &str = "(no location)";
const SEAL_MISMATCH_TAG: &str = " [SEAL MISMATCH]";
const ELLIPSIS: &str = "\u{2026}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortField {
    Priority,
    Added,
    Id,
}

impl SortField {
    pub const ALL: [Self; 3] = [Self::Priority, Self::Added, Self::Id];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Priority => "priority",
            Self::Added => "added",
            Self::Id => "id",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.name() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortSpec {
    pub field: SortField,
    pub descending: bool,
}

pub const DEFAULT_SORT: [SortSpec; 2] = [
    SortSpec {
        field: SortField::Priority,
        descending: false,
    },
    SortSpec {
        field: SortField::Added,
        descending: false,
    },
];

pub fn parse_csv(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn parse_priorities(text: &str) -> Result<Vec<i64>, Error> {
    parse_csv(text)
        .into_iter()
        .map(|item| {
            let priority: i64 = item
                .parse()
                .map_err(|_| Error::usage(format!("invalid priority '{item}'")))?;
            if (PRIORITY_MIN..=PRIORITY_MAX).contains(&priority) {
                Ok(priority)
            } else {
                Err(Error::usage(format!(
                    "priority {priority} is outside {PRIORITY_MIN}..{PRIORITY_MAX}"
                )))
            }
        })
        .collect()
}

pub fn parse_sort(text: &str) -> Result<Vec<SortSpec>, Error> {
    if text.trim().is_empty() {
        return Ok(DEFAULT_SORT.to_vec());
    }
    parse_csv(text)
        .into_iter()
        .map(|item| {
            let (descending, name) = item
                .strip_prefix('-')
                .map_or((false, item.as_str()), |rest| (true, rest));
            SortField::parse(name)
                .map(|field| SortSpec { field, descending })
                .ok_or_else(|| Error::SortField {
                    field: name.to_owned(),
                    allowed: SortField::ALL.map(SortField::name).join(", "),
                })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DurationUnit {
    Nanosecond,
    Microsecond,
    Millisecond,
    Second,
    Minute,
    Hour,
    Day,
    Week,
}

impl DurationUnit {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "ns" => Self::Nanosecond,
            "us" | "\u{b5}s" => Self::Microsecond,
            "ms" => Self::Millisecond,
            "sec" => Self::Second,
            "min" => Self::Minute,
            "hr" => Self::Hour,
            "day" => Self::Day,
            "wk" => Self::Week,
            _ => return None,
        })
    }

    const fn nanos(self) -> f64 {
        match self {
            Self::Nanosecond => 1.0,
            Self::Microsecond => 1e3,
            Self::Millisecond => 1e6,
            Self::Second => 1e9,
            Self::Minute => 6e10,
            Self::Hour => 3.6e12,
            Self::Day => 8.64e13,
            Self::Week => 6.048e14,
        }
    }
}

fn parse_duration(value: &str) -> Option<SignedDuration> {
    let split = value.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (number, unit) = value.split_at(split);
    if unit.is_empty() || !unit.chars().all(|c| c.is_alphabetic() || c == '\u{b5}') {
        return None;
    }
    let magnitude: f64 = number.parse().ok()?;
    let nanos = magnitude * DurationUnit::parse(unit)?.nanos();
    Some(SignedDuration::from_nanos(nanos as i64))
}

fn looks_like_duration(value: &str) -> bool {
    let digits = value.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    let rest = &value[digits..];
    let rest = match rest.strip_prefix('.') {
        Some(fraction) => {
            let fraction_digits = fraction.chars().take_while(char::is_ascii_digit).count();
            if fraction_digits == 0 {
                return false;
            }
            &fraction[fraction_digits..]
        }
        None => rest,
    };
    !rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_lowercase() && c.is_alphabetic() || c == '\u{b5}')
}

fn bare_date(value: &str) -> Option<civil::Date> {
    let bytes = value.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        });
    if shaped { value.parse().ok() } else { None }
}

fn local_instant(civil: civil::DateTime) -> Option<Timestamp> {
    TimeZone::system()
        .to_ambiguous_zoned(civil)
        .compatible()
        .ok()
        .map(|z| z.timestamp())
}

fn parse_datetime(value: &str) -> Option<Timestamp> {
    if let Ok((naive, offset)) = dtparse::parse(value) {
        use chrono::{Datelike, Timelike};
        let civil = civil::DateTime::new(
            i16::try_from(naive.year()).ok()?,
            i8::try_from(naive.month()).ok()?,
            i8::try_from(naive.day()).ok()?,
            i8::try_from(naive.hour()).ok()?,
            i8::try_from(naive.minute()).ok()?,
            i8::try_from(naive.second()).ok()?,
            i32::try_from(naive.nanosecond()).ok()?,
        )
        .ok()?;
        return match offset {
            Some(fixed) => {
                let offset =
                    jiff::tz::Offset::from_seconds(chrono::Offset::fix(&fixed).local_minus_utc())
                        .ok()?;
                offset.to_timestamp(civil).ok()
            }
            None => local_instant(civil),
        };
    }
    let nanos: i64 = value.parse().ok()?;
    Timestamp::from_nanosecond(i128::from(nanos)).ok()
}

pub fn resolve_time(value: &str, now: Timestamp, until: bool) -> Result<Timestamp, Error> {
    let invalid = || Error::InvalidTime {
        value: value.to_owned(),
    };
    if looks_like_duration(value) {
        let duration = parse_duration(value).ok_or_else(invalid)?;
        return now.checked_sub(duration).map_err(|_| invalid());
    }
    let parsed = parse_datetime(value).ok_or_else(invalid)?;
    if until {
        if let Some(date) = bare_date(value) {
            let next = date
                .checked_add(jiff::Span::new().days(1))
                .map_err(|_| invalid())?;
            let midnight = local_instant(next.at(0, 0, 0, 0)).ok_or_else(invalid)?;
            return midnight
                .checked_sub(SignedDuration::from_nanos(1))
                .map_err(|_| invalid());
        }
    }
    Ok(parsed)
}

pub enum Needle {
    Plain(String),
    Pattern(Regex),
}

impl Needle {
    pub fn new(query: &str, regex: bool) -> Result<Self, Error> {
        if regex {
            Regex::new(&format!("(?i){query}"))
                .map(Self::Pattern)
                .map_err(|source| Error::InvalidRegex { source })
        } else {
            Ok(Self::Plain(query.to_lowercase()))
        }
    }

    fn matches(&self, haystack: &str) -> bool {
        match self {
            Self::Plain(needle) => haystack.to_lowercase().contains(needle),
            Self::Pattern(pattern) => pattern.is_match(haystack),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatusScope {
    #[default]
    Open,
    Resolved,
    All,
}

impl StatusScope {
    const fn admits(self, entry: &Entry) -> bool {
        match self {
            Self::Open => entry.resolution.is_none(),
            Self::Resolved => entry.resolution.is_some(),
            Self::All => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    Blocked,
}

#[derive(Default)]
pub struct Query {
    pub scope: StatusScope,
    pub readiness: Option<Readiness>,
    pub limit: Option<usize>,
    pub sort: Vec<SortSpec>,
    pub priority: Option<Vec<i64>>,
    pub tags: Option<Vec<String>>,
    pub commit: Option<String>,
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
    pub path: Option<Vec<String>>,
    pub globs: Option<PathMatcher>,
    pub search: Option<Needle>,
}

impl Query {
    fn keeps(&self, entry: &Entry, resolved: &HashSet<EntryId>) -> bool {
        self.scope.admits(entry)
            && self.readiness.is_none_or(|wanted| {
                (wanted == Readiness::Blocked) == has_open_blocker(entry, resolved)
            })
            && self
                .priority
                .as_ref()
                .is_none_or(|set| set.contains(&entry.priority))
            && self
                .tags
                .as_ref()
                .is_none_or(|set| entry.tags.iter().any(|tag| set.contains(tag)))
            && self
                .commit
                .as_ref()
                .is_none_or(|prefix| entry.added_at_commit.as_str().starts_with(prefix))
            && self.since.is_none_or(|since| entry.added >= since)
            && self.until.is_none_or(|until| entry.added <= until)
            && self.path.as_ref().is_none_or(|part| {
                entry.locations.iter().any(|l| {
                    let stored = crate::pathspec::lexical(&l.path);
                    part.iter().any(|form| stored.contains(form.as_str()))
                })
            })
            && self
                .globs
                .as_ref()
                .is_none_or(|globs| globs.matches_any(&entry.locations))
            && self.search.as_ref().is_none_or(|needle| {
                needle.matches(&entry.note)
                    || needle.matches(entry.id.as_str())
                    || entry.tags.iter().any(|tag| needle.matches(tag))
                    || entry.locations.iter().any(|l| needle.matches(&l.path))
            })
    }

    pub fn run(&self, entries: Vec<Entry>) -> Vec<Entry> {
        let resolved = resolved_ids(&entries);
        let mut found: Vec<Entry> = entries
            .into_iter()
            .filter(|e| self.keeps(e, &resolved))
            .collect();
        let mut specs = self.sort.clone();
        if !specs.iter().any(|s| s.field == SortField::Id) {
            specs.push(SortSpec {
                field: SortField::Id,
                descending: false,
            });
        }
        found.sort_by(|a, b| compare(&specs, a, b));
        if let Some(limit) = self.limit {
            found.truncate(limit);
        }
        found
    }
}

fn compare(specs: &[SortSpec], a: &Entry, b: &Entry) -> Ordering {
    for spec in specs {
        let ordering = match spec.field {
            SortField::Priority => directed(a.priority.cmp(&b.priority), spec.descending),
            SortField::Added => directed(a.added.cmp(&b.added), spec.descending),
            SortField::Id => directed(a.id.cmp(&b.id), spec.descending),
        };
        if ordering != Ordering::Equal {
            return ordering;
        }
    }
    Ordering::Equal
}

const fn directed(ordering: Ordering, descending: bool) -> Ordering {
    if descending {
        ordering.reverse()
    } else {
        ordering
    }
}

fn one_line(note: &str) -> String {
    let first = note.lines().next().unwrap_or_default();
    if first.len() <= NOTE_WIDTH {
        return first.to_owned();
    }
    let mut cut = NOTE_WIDTH - 1;
    while !first.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}{ELLIPSIS}", &first[..cut])
}

pub fn tags_label(tags: &[String]) -> String {
    if tags.is_empty() {
        "-".role(Role::Muted).to_string()
    } else {
        tags.join(",").role(Role::Tag).to_string()
    }
}

pub fn seal_failures(entries: &[Entry]) -> usize {
    entries.iter().filter(|entry| !entry.seal_valid()).count()
}

pub fn report_seal_failures(count: usize) {
    if count > 0 {
        eprintln!(
            "{} {} seal; run backlog check",
            crate::plural::entries(count),
            crate::plural::fail(count)
        );
    }
}

pub fn entry_json(entry: &Entry) -> Result<serde_json::Value, Error> {
    let mut value = serde_json::to_value(entry).map_err(|source| Error::Json { source })?;
    if let Some(object) = value.as_object_mut() {
        object.insert(
            "seal_ok".to_owned(),
            serde_json::Value::Bool(entry.seal_valid()),
        );
        object.insert(
            "line".to_owned(),
            serde_json::Value::String(entry_line(&entry.id, entry.priority, &entry.note)),
        );
    }
    Ok(value)
}

pub fn render_list(entries: &[Entry]) -> String {
    let mut blocks = Vec::with_capacity(entries.len());
    for entry in entries {
        let place = match entry.locations.split_first() {
            None => NO_LOCATION.role(Role::Muted).to_string(),
            Some((first, [])) => first.display().role(Role::Path).to_string(),
            Some((first, rest)) => format!(
                "{} {}",
                first.display().role(Role::Path),
                format!("(+{})", rest.len()).role(Role::Muted)
            ),
        };
        let date = date_part(entry.added).role(Role::Date);
        let state = entry.resolution.as_ref().map_or_else(String::new, |r| {
            format!(
                "  {}",
                format!("[resolved {}]", date_part(r.resolved)).role(Role::Success)
            )
        });
        let seal = if entry.seal_valid() {
            String::new()
        } else {
            SEAL_MISMATCH_TAG.role(Role::Warning).to_string()
        };
        blocks.push(format!(
            "{}  {}  {}  {}  {}{}{}\n    {}",
            (&entry.id).role(Role::Id),
            theming::priority(entry.priority),
            tags_label(&entry.tags),
            date,
            place,
            state,
            seal,
            one_line(&entry.note)
        ));
    }
    blocks.join("\n")
}

fn local_civil(instant: Timestamp) -> civil::DateTime {
    TimeZone::system().to_datetime(instant)
}

fn date_part(instant: Timestamp) -> String {
    let civil = local_civil(instant);
    format!(
        "{:04}-{:02}-{:02}",
        civil.year(),
        civil.month(),
        civil.day()
    )
}

pub fn date_time_part(instant: Timestamp) -> String {
    let civil = local_civil(instant);
    format!(
        "{} {:02}:{:02}",
        date_part(instant),
        civil.hour(),
        civil.minute()
    )
}
