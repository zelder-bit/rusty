//! Offline reading of a search request: picks out file types ("PDFs",
//! "photos") and times ("last week", "in March") so the built-in search can
//! filter on them, and leaves the topic ("about invoices") for the embedding
//! model. No AI involved: a short list of small recognizers, English only for
//! the filters (the topic itself can be in any language the model knows).

use super::search::Filter;
use crate::fileops::Kind;
use gtk::glib;

/// What `parse` found.
#[derive(Debug, Default)]
pub struct Parsed {
    pub filter: Filter,
    /// The words left for the model; may be empty.
    pub topic: String,
    /// One line for above the results, e.g. "PDFs, the last 7 days, about “invoices”".
    pub explanation: String,
}

/// Words that name a kind of item.
const KIND_WORDS: &[(&[&str], Kind)] = &[
    (&["pdf", "pdfs"], Kind::Pdf),
    (&["photo", "photos", "image", "images", "picture", "pictures", "pic", "pics", "screenshot", "screenshots"], Kind::Image),
    (&["video", "videos", "movie", "movies", "clip", "clips", "film", "films"], Kind::Video),
    (&["song", "songs", "music", "audio", "track", "tracks", "recording", "recordings"], Kind::Audio),
    (&["document", "documents", "doc", "docs"], Kind::Document),
    (&["spreadsheet", "spreadsheets", "sheet", "sheets", "excel"], Kind::Spreadsheet),
    (&["presentation", "presentations", "slides", "slideshow", "powerpoint"], Kind::Presentation),
    (&["archive", "archives", "zip", "zips", "tarball", "tarballs"], Kind::Archive),
    (&["code", "script", "scripts", "source"], Kind::Code),
    (&["folder", "folders", "directory", "directories"], Kind::Folder),
];

/// Extensions people type: ".mp3", or "docx files".
const EXT_WORDS: &[&str] = &[
    "docx", "doc", "odt", "rtf", "txt", "md", "csv", "xlsx", "xls", "ods", "pptx", "ppt", "odp", "jpg", "jpeg", "png", "gif", "webp", "svg", "heic",
    "raw", "mp3", "flac", "ogg", "wav", "m4a", "mp4", "mkv", "webm", "mov", "avi", "zip", "tar", "gz", "7z", "rar", "iso", "deb", "rpm", "appimage",
    "py", "rs", "js", "ts", "sh", "json", "xml", "html", "epub", "torrent",
];

/// Words that carry no topic.
const FILLER: &[&str] = &[
    "a", "an", "the", "my", "our", "some", "any", "all", "files", "file", "stuff", "things", "from", "about", "with", "of", "on", "in", "for", "to",
    "that", "which", "where", "are", "is", "were", "was", "i", "me", "find", "show", "search", "look", "looking", "get", "list", "mention",
    "mentioning", "regarding", "containing", "contain", "contains", "related", "named", "called", "made", "created", "modified", "changed", "edited",
    "saved", "downloaded", "since", "during", "and", "or", "type", "kind", "may", "might", "can", "could", "have", "has", "had",
];

/// Words before a month or year that make it a date ("in May", "since 2024").
const DATE_PREPS: &[&str] = &["in", "from", "during", "since", "of"];

const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

/// Abbreviations people write for months (index into `MONTHS`).
const MONTH_ABBRS: &[(&str, usize)] =
    &[("jan", 0), ("feb", 1), ("mar", 2), ("apr", 3), ("jun", 5), ("jul", 6), ("aug", 7), ("sep", 8), ("sept", 8), ("oct", 9), ("nov", 10), ("dec", 11)];

/// Months that are also ordinary words: like abbreviations, they only count
/// next to a preposition or a year.
const SHY_MONTHS: &[&str] = &["march", "may"];

enum Found {
    Kind(Kind),
    Ext(String),
    /// Modified in [from, to), with how to say it.
    Range(glib::DateTime, glib::DateTime, String),
}

/// The request's words (lower case) and the start of today.
struct Ctx {
    words: Vec<String>,
    today: glib::DateTime,
}

impl Ctx {
    fn at(&self, i: usize) -> &str {
        self.words.get(i).map(String::as_str).unwrap_or("")
    }

    fn prev(&self, i: usize) -> &str {
        if i == 0 { "" } else { self.at(i - 1) }
    }

    fn tomorrow(&self) -> glib::DateTime {
        self.today.add_days(1).unwrap_or_else(|_| self.today.clone())
    }

    /// From `days` days ago to the end of today.
    fn last_days(&self, days: i32) -> Found {
        let from = self.today.add_days(-days).unwrap_or_else(|_| self.today.clone());
        Found::Range(from, self.tomorrow(), format!("the last {days} days"))
    }
}

/// A recognizer looks at the words from `i` on and returns what it found and
/// how many words it used (at least 1).
type Recognizer = fn(&Ctx, usize) -> Option<(Found, usize)>;

const RECOGNIZERS: &[Recognizer] = &[kind_word, extension, day_word, this_unit, last_unit, last_n_units, recently, month, year];

fn kind_word(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    let (_, kind) = KIND_WORDS.iter().find(|(ws, _)| ws.contains(&c.at(i)))?;
    Some((Found::Kind(*kind), 1))
}

fn extension(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    let w = c.at(i);
    let ext = match w.strip_prefix('.') {
        Some(e) => e,
        None if matches!(c.at(i + 1), "file" | "files") => w,
        None => return None,
    };
    EXT_WORDS.contains(&ext).then(|| (Found::Ext(ext.to_string()), 1))
}

fn day_word(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    match c.at(i) {
        "today" => Some((Found::Range(c.today.clone(), c.tomorrow(), "today".into()), 1)),
        "yesterday" => Some((Found::Range(c.today.add_days(-1).ok()?, c.today.clone(), "yesterday".into()), 1)),
        _ => None,
    }
}

/// "this week" (from Monday), "this month", "this year".
fn this_unit(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    if c.at(i) != "this" {
        return None;
    }
    let t = &c.today;
    let from = match c.at(i + 1) {
        "week" => t.add_days(1 - t.day_of_week()).ok()?,
        "month" => glib::DateTime::from_local(t.year(), t.month(), 1, 0, 0, 0.0).ok()?,
        "year" => glib::DateTime::from_local(t.year(), 1, 1, 0, 0, 0.0).ok()?,
        _ => return None,
    };
    Some((Found::Range(from, c.tomorrow(), format!("this {}", c.at(i + 1))), 2))
}

/// "last week", "past month", "last year": that many days back.
fn last_unit(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    if !matches!(c.at(i), "last" | "past") {
        return None;
    }
    let days = unit_days(c.at(i + 1))?;
    Some((c.last_days(days), 2))
}

/// "last 3 days", "past 2 weeks".
fn last_n_units(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    if !matches!(c.at(i), "last" | "past") {
        return None;
    }
    let n: i32 = c.at(i + 1).parse().ok().filter(|n| (1..=3650).contains(n))?;
    let days = unit_days(c.at(i + 2).trim_end_matches('s'))?;
    Some((c.last_days((n * days).min(36_500)), 3))
}

fn unit_days(unit: &str) -> Option<i32> {
    match unit {
        "day" => Some(1),
        "week" => Some(7),
        "month" => Some(31),
        "year" => Some(366),
        _ => None,
    }
}

fn recently(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    matches!(c.at(i), "recent" | "recently" | "lately").then(|| (c.last_days(7), 1))
}

/// "January", "in May", "Sept 2025", "since June". Without a year: the latest
/// such month that isn't in the future.
fn month(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    let w = c.at(i);
    let full = MONTHS.iter().position(|m| *m == w);
    let abbr = MONTH_ABBRS.iter().find(|(a, _)| *a == w).map(|(_, m)| *m);
    let m = full.or(abbr)?;
    let year_word = c.at(i + 1).parse::<i32>().ok().filter(|y| (1970..=2200).contains(y));
    let shy = abbr.is_some() || SHY_MONTHS.contains(&w);
    if shy && year_word.is_none() && !DATE_PREPS.contains(&c.prev(i)) {
        return None;
    }
    let month = m as i32 + 1;
    let t = &c.today;
    let year = year_word.unwrap_or(if month <= t.month() { t.year() } else { t.year() - 1 });
    let from = glib::DateTime::from_local(year, month, 1, 0, 0, 0.0).ok()?;
    let mut name = MONTHS[m].to_string();
    name[..1].make_ascii_uppercase();
    let found = if c.prev(i) == "since" {
        Found::Range(from, c.tomorrow(), format!("since {name} {year}"))
    } else {
        Found::Range(from.clone(), from.add_months(1).ok()?, format!("{name} {year}"))
    };
    Some((found, if year_word.is_some() { 2 } else { 1 }))
}

/// "in 2024", "since 2023". A bare number ("top 2000 songs") isn't a year.
fn year(c: &Ctx, i: usize) -> Option<(Found, usize)> {
    let y: i32 = c.at(i).parse().ok().filter(|y| (1990..=c.today.year() + 1).contains(y))?;
    if !DATE_PREPS.contains(&c.prev(i)) {
        return None;
    }
    let from = glib::DateTime::from_local(y, 1, 1, 0, 0, 0.0).ok()?;
    let found = if c.prev(i) == "since" {
        Found::Range(from, c.tomorrow(), format!("since {y}"))
    } else {
        Found::Range(from.clone(), from.add_years(1).ok()?, y.to_string())
    };
    Some((found, 1))
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Pdf => "PDFs",
        Kind::Image => "images",
        Kind::Video => "videos",
        Kind::Audio => "audio",
        Kind::Document => "documents",
        Kind::Spreadsheet => "spreadsheets",
        Kind::Presentation => "presentations",
        Kind::Archive => "archives",
        Kind::Code => "code",
        Kind::Folder => "folders",
        _ => "files",
    }
}

/// Read the filters out of `request`; `now` is the current local time.
pub fn parse(request: &str, now: &glib::DateTime) -> Parsed {
    let words: Vec<&str> = request
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '?' | '!' | ';'))
        .map(|w| w.trim_matches(|c: char| matches!(c, '"' | '“' | '”' | '\'' | '(' | ')')))
        .filter(|w| !w.is_empty())
        .collect();
    let Ok(today) = glib::DateTime::from_local(now.year(), now.month(), now.day_of_month(), 0, 0, 0.0) else {
        return Parsed { topic: request.trim().to_string(), ..Default::default() };
    };
    let c = Ctx { words: words.iter().map(|w| w.to_lowercase()).collect(), today };
    let mut out = Parsed::default();
    let mut said: Vec<String> = vec![];
    let mut topic: Vec<&str> = vec![];
    let mut i = 0;
    while i < words.len() {
        let Some((found, used)) = RECOGNIZERS.iter().find_map(|r| r(&c, i)) else {
            if !FILLER.contains(&c.at(i)) {
                topic.push(words[i]);
            }
            i += 1;
            continue;
        };
        match found {
            Found::Kind(k) if !out.filter.kinds.contains(&k) => {
                out.filter.kinds.push(k);
                said.push(kind_label(k).into());
            }
            Found::Ext(e) if !out.filter.exts.contains(&e) => {
                said.push(format!(".{e}"));
                out.filter.exts.push(e);
            }
            // The first time named wins.
            Found::Range(from, to, label) if out.filter.after.is_none() => {
                out.filter.after = Some(from.to_unix().max(0) as u64);
                out.filter.before = Some(to.to_unix().max(0) as u64);
                said.push(label);
            }
            _ => {}
        }
        i += used.max(1);
    }
    out.topic = topic.join(" ");
    if !out.topic.is_empty() {
        said.push(format!("about “{}”", out.topic));
    }
    let explanation = said.join(", ");
    let mut chars = explanation.chars();
    out.explanation = chars.next().map(|f| f.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> glib::DateTime {
        glib::DateTime::from_local(2026, 12, 9, 10, 0, 0.0).unwrap() // a Wednesday
    }

    fn day(s: &str) -> u64 {
        let p: Vec<i32> = s.split('-').map(|x| x.parse().unwrap()).collect();
        glib::DateTime::from_local(p[0], p[1], p[2], 0, 0, 0.0).unwrap().to_unix() as u64
    }

    fn range(p: &Parsed) -> (Option<u64>, Option<u64>) {
        (p.filter.after, p.filter.before)
    }

    #[test]
    fn kinds_times_and_topic() {
        let p = parse("PDFs from last week about invoices", &now());
        assert_eq!(p.filter.kinds, vec![Kind::Pdf]);
        assert_eq!(range(&p), (Some(day("2026-12-02")), Some(day("2026-12-10"))));
        assert_eq!(p.topic, "invoices");
        assert_eq!(p.explanation, "PDFs, the last 7 days, about “invoices”");
    }

    #[test]
    fn months_and_years() {
        let p = parse("beach photos from March", &now());
        assert_eq!(p.filter.kinds, vec![Kind::Image]);
        assert_eq!(range(&p), (Some(day("2026-03-01")), Some(day("2026-04-01"))));
        assert_eq!(p.topic, "beach");
        assert_eq!(range(&parse("tax stuff december", &now())).0, Some(day("2026-12-01")));
        assert_eq!(range(&parse("receipts from january", &now())).0, Some(day("2026-01-01")));
        assert_eq!(range(&parse("receipts from feb", &now())).0, Some(day("2026-02-01")));
        assert_eq!(range(&parse("notes from 2024", &now())), (Some(day("2024-01-01")), Some(day("2025-01-01"))));
        assert_eq!(range(&parse("may 2025 trip", &now())).0, Some(day("2025-05-01")));
        assert_eq!(range(&parse("since June", &now())), (Some(day("2026-06-01")), Some(day("2026-12-10"))));
    }

    #[test]
    fn ordinary_words_stay_words() {
        let p = parse("files that may contain passwords", &now());
        assert_eq!(range(&p), (None, None));
        assert_eq!(p.topic, "passwords");
        let p = parse("top 2000 songs", &now());
        assert_eq!(p.filter.kinds, vec![Kind::Audio]);
        assert_eq!(range(&p), (None, None));
        assert_eq!(p.topic, "top 2000");
        assert_eq!(range(&parse("march band sheet music", &now())), (None, None));
        assert_eq!(range(&parse("receipts from marc jacobs", &now())), (None, None));
        assert_eq!(range(&parse("receipts from decem", &now())), (None, None));
        let p = parse("rechnung von amazon", &now());
        assert!(p.filter.kinds.is_empty() && p.filter.after.is_none());
        assert_eq!(p.topic, "rechnung von amazon");
    }

    #[test]
    fn relative_ranges() {
        let p = parse("screenshots from the last 3 days", &now());
        assert_eq!(p.filter.kinds, vec![Kind::Image]);
        assert_eq!(range(&p).0, Some(day("2026-12-06")));
        assert_eq!(range(&parse("yesterday", &now())), (Some(day("2026-12-08")), Some(day("2026-12-09"))));
        assert_eq!(range(&parse("this month", &now())).0, Some(day("2026-12-01")));
        assert_eq!(range(&parse("this week", &now())).0, Some(day("2026-12-07")));
        assert_eq!(range(&parse("this year", &now())).0, Some(day("2026-01-01")));
    }

    #[test]
    fn half_finished_phrases_dont_crash_or_eat_the_topic() {
        let p = parse("invoices from the last 3", &now());
        assert_eq!(range(&p), (None, None));
        assert!(p.topic.contains("invoices"));
        let p = parse("last 3 invoices", &now());
        assert_eq!(range(&p), (None, None));
        assert!(p.topic.contains("invoices"));
        for s in ["last", "past", "this", "in", "since", "last 3", "", "  ", ".", "pdf files", "the last 99999999999 years", "ünïcödé"] {
            let _ = parse(s, &now());
        }
    }

    #[test]
    fn extensions() {
        let p = parse(".docx files about the budget", &now());
        assert_eq!(p.filter.exts, vec!["docx"]);
        assert_eq!(p.topic, "budget");
        assert_eq!(parse("mp3 files", &now()).filter.exts, vec!["mp3"]);
        assert!(parse("md notes", &now()).filter.exts.is_empty());
    }
}
