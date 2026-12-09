//! Offline reading of a search request: picks out file types ("PDFs",
//! "photos") and times ("last week", "in March") so the built-in search can
//! filter on them, and leaves the topic ("about invoices") for the embedding
//! model. No AI involved: a small word list, English only for the filters
//! (the topic itself can be in any language the model knows).

use super::search::Query;
use gtk::glib;

/// Words that name a kind of item, and the `search::KINDS` id they mean.
const KIND_WORDS: &[(&[&str], &str)] = &[
    (&["pdf", "pdfs"], "pdf"),
    (&["photo", "photos", "image", "images", "picture", "pictures", "pic", "pics", "screenshot", "screenshots"], "image"),
    (&["video", "videos", "movie", "movies", "clip", "clips", "film", "films"], "video"),
    (&["song", "songs", "music", "audio", "track", "tracks", "recording", "recordings"], "audio"),
    (&["document", "documents", "doc", "docs"], "document"),
    (&["spreadsheet", "spreadsheets", "sheet", "sheets", "excel"], "spreadsheet"),
    (&["presentation", "presentations", "slides", "slideshow", "powerpoint"], "presentation"),
    (&["archive", "archives", "zip", "zips", "tarball", "tarballs"], "archive"),
    (&["code", "script", "scripts", "source"], "code"),
    (&["folder", "folders", "directory", "directories"], "folder"),
];

/// Extensions people type as words ("docx files", ".mp3").
const EXT_WORDS: &[&str] = &[
    "docx", "doc", "odt", "rtf", "txt", "md", "csv", "xlsx", "xls", "ods", "pptx", "ppt", "odp", "jpg", "jpeg", "png", "gif", "webp", "svg", "heic", "raw",
    "mp3", "flac", "ogg", "wav", "m4a", "mp4", "mkv", "webm", "mov", "avi", "zip", "tar", "gz", "7z", "rar", "iso", "deb", "rpm", "appimage", "py", "rs", "js",
    "ts", "sh", "json", "xml", "html", "epub", "torrent",
];

/// Words that carry no topic.
const FILLER: &[&str] = &[
    "a",
    "an",
    "the",
    "my",
    "our",
    "some",
    "any",
    "all",
    "files",
    "file",
    "stuff",
    "things",
    "from",
    "about",
    "with",
    "of",
    "on",
    "in",
    "for",
    "to",
    "that",
    "which",
    "where",
    "are",
    "is",
    "were",
    "was",
    "i",
    "me",
    "find",
    "show",
    "search",
    "look",
    "looking",
    "get",
    "list",
    "mention",
    "mentioning",
    "regarding",
    "containing",
    "contain",
    "contains",
    "related",
    "named",
    "called",
    "made",
    "created",
    "modified",
    "changed",
    "edited",
    "saved",
    "downloaded",
    "since",
    "during",
    "between",
    "and",
    "or",
    "type",
    "kind",
    "ago",
];

const MONTHS: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];

/// The filters found in `request`, and what's left as the topic.
pub fn parse(request: &str, today: &glib::DateTime) -> (Query, String) {
    let words: Vec<String> = request
        .split(|c: char| c.is_whitespace() || c == ',' || c == '?' || c == '!')
        .filter(|w| !w.is_empty())
        .map(|w| w.trim_matches(|c: char| c == '"' || c == '“' || c == '”' || c == '\'').to_string())
        .collect();
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let mut used = vec![false; words.len()];
    let mut q = Query::default();
    let mut said = vec![];

    // Kinds and extensions.
    for (i, w) in lower.iter().enumerate() {
        if let Some((_, kind)) = KIND_WORDS.iter().find(|(ws, _)| ws.contains(&w.as_str())) {
            if !q.kinds.iter().any(|k| k == kind) {
                q.kinds.push(kind.to_string());
                said.push(kind_label(kind));
            }
            used[i] = true;
        } else if let Some(ext) = w.strip_prefix('.').filter(|e| EXT_WORDS.contains(e)).or_else(|| EXT_WORDS.contains(&w.as_str()).then_some(w.as_str())) {
            // "doc" is also a kind word; plain extension words only count with a dot or next to "file(s)".
            let next_is_file = lower.get(i + 1).is_some_and(|n| n == "file" || n == "files");
            if w.starts_with('.') || next_is_file || !matches!(ext, "md" | "doc" | "raw" | "iso") {
                q.extensions.push(ext.to_string());
                said.push(format!(".{ext}"));
                used[i] = true;
            }
        }
    }
    // A "pdf" kind plus a "pdf" extension says the same thing twice.
    if q.kinds.iter().any(|k| k == "pdf") {
        q.extensions.retain(|e| e != "pdf");
    }

    // Times.
    let day = |d: &glib::DateTime| d.format("%Y-%m-%d").map(|s| s.to_string()).ok();
    let start_of_day = glib::DateTime::from_local(today.year(), today.month(), today.day_of_month(), 0, 0, 0.0).ok();
    let mut set_range = |from: Option<glib::DateTime>, to: Option<glib::DateTime>, what: String, idx: &[usize], used: &mut Vec<bool>| {
        if q.modified_after.is_some() || q.modified_before.is_some() {
            return;
        }
        q.modified_after = from.as_ref().and_then(day);
        q.modified_before = to.as_ref().and_then(day);
        said.push(what);
        for &i in idx {
            used[i] = true;
        }
    };
    for i in 0..lower.len() {
        let w = lower[i].as_str();
        let next = lower.get(i + 1).map(String::as_str);
        let Some(sod) = start_of_day.clone() else {
            break;
        };
        match (w, next) {
            ("today", _) => set_range(Some(sod.clone()), Some(sod.clone()), "today".into(), &[i], &mut used),
            ("yesterday", _) => {
                let y = sod.add_days(-1).ok();
                set_range(y.clone(), y, "yesterday".into(), &[i], &mut used)
            }
            ("this" | "past" | "last", Some("week" | "month" | "year")) | ("recent" | "recently" | "lately", _) => {
                let unit = if matches!(w, "recent" | "recently" | "lately") { "week" } else { next.unwrap_or("week") };
                let days = match unit {
                    "week" => 7,
                    "month" => 31,
                    _ => 366,
                };
                let what = if matches!(w, "recent" | "recently" | "lately") { "the last 7 days".to_string() } else { format!("the last {days} days") };
                let idx: Vec<usize> = if matches!(w, "recent" | "recently" | "lately") { vec![i] } else { vec![i, i + 1] };
                set_range(sod.add_days(-days).ok(), Some(sod.clone()), what, &idx, &mut used)
            }
            ("last" | "past", Some(n)) if n.parse::<i32>().is_ok() => {
                let n: i32 = n.parse().unwrap_or(1).clamp(1, 3650);
                let unit = lower.get(i + 2).map(String::as_str).unwrap_or("days");
                let days = match unit.trim_end_matches('s') {
                    "week" => n * 7,
                    "month" => n * 31,
                    "year" => n * 366,
                    _ => n,
                };
                set_range(sod.add_days(-days).ok(), Some(sod.clone()), format!("the last {days} days"), &[i, i + 1, i + 2], &mut used)
            }
            _ => {
                if let Some(m) =
                    MONTHS.iter().position(|m| *m == w || (w.len() >= 3 && m.starts_with(w) && w != "mar" && w != "may" || w == "sept" && *m == "september"))
                {
                    // "March" or "March 2025": the latest such month not in the future.
                    let year_word = next.and_then(|n| n.parse::<i32>().ok()).filter(|y| (1970..=2200).contains(y));
                    let month = m as i32 + 1;
                    let year = year_word.unwrap_or(if month <= today.month() { today.year() } else { today.year() - 1 });
                    let from = glib::DateTime::from_local(year, month, 1, 0, 0, 0.0).ok();
                    let to = from.as_ref().and_then(|f| f.add_months(1).ok()).and_then(|t| t.add_days(-1).ok());
                    let mut idx = vec![i];
                    if year_word.is_some() {
                        idx.push(i + 1);
                    }
                    set_range(from, to, format!("{} {year}", capitalize(MONTHS[m])), &idx, &mut used);
                } else if let Ok(y) = w.parse::<i32>() {
                    let follows_month = i > 0 && MONTHS.iter().any(|m| *m == lower[i - 1]);
                    if (1990..=2200).contains(&y) && !follows_month && !used[i] {
                        let from = glib::DateTime::from_local(y, 1, 1, 0, 0, 0.0).ok();
                        let to = glib::DateTime::from_local(y, 12, 31, 0, 0, 0.0).ok();
                        set_range(from, to, y.to_string(), &[i], &mut used);
                    }
                }
            }
        }
    }

    let topic: Vec<&str> =
        words.iter().zip(&lower).zip(&used).filter(|((_, l), u)| !**u && !FILLER.contains(&l.as_str())).map(|((w, _), _)| w.as_str()).collect();
    let topic = topic.join(" ");
    let mut explanation = said.join(", ");
    if !topic.is_empty() {
        if !explanation.is_empty() {
            explanation.push_str(", ");
        }
        explanation.push_str(&format!("about “{topic}”"));
    }
    q.explanation = capitalize(&explanation);
    (q, topic)
}

fn kind_label(kind: &str) -> String {
    match kind {
        "pdf" => "PDFs".into(),
        "image" => "images".into(),
        "audio" => "audio".into(),
        "code" => "code".into(),
        other => format!("{other}s"),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn today() -> glib::DateTime {
        glib::DateTime::from_local(2026, 12, 9, 10, 0, 0.0).unwrap()
    }

    #[test]
    fn reads_kinds_times_and_topic() {
        let (q, topic) = parse("PDFs from last week about invoices", &today());
        assert_eq!(q.kinds, vec!["pdf"]);
        assert_eq!(q.modified_after.as_deref(), Some("2026-12-02"));
        assert_eq!(q.modified_before.as_deref(), Some("2026-12-09"));
        assert_eq!(topic, "invoices");
        assert_eq!(q.explanation, "PDFs, the last 7 days, about “invoices”");
    }

    #[test]
    fn months_years_and_extensions() {
        let (q, topic) = parse("beach photos from March", &today());
        assert_eq!(q.kinds, vec!["image"]);
        assert_eq!(q.modified_after.as_deref(), Some("2026-03-01"));
        assert_eq!(q.modified_before.as_deref(), Some("2026-03-31"));
        assert_eq!(topic, "beach");
        // A month after this one means last year's.
        let (q, _) = parse("tax stuff december", &today());
        assert_eq!(q.modified_after.as_deref(), Some("2026-12-01"));
        let (q, _) = parse("notes from 2024", &today());
        assert_eq!((q.modified_after.as_deref(), q.modified_before.as_deref()), (Some("2024-01-01"), Some("2024-12-31")));
        let (q, topic) = parse(".docx files about the budget", &today());
        assert_eq!(q.extensions, vec!["docx"]);
        assert_eq!(topic, "budget");
        let (q, topic) = parse("rechnung von amazon", &today());
        assert!(q.kinds.is_empty() && q.modified_after.is_none());
        assert_eq!(topic, "rechnung von amazon");
    }

    #[test]
    fn relative_ranges() {
        let (q, _) = parse("screenshots from the last 3 days", &today());
        assert_eq!(q.kinds, vec!["image"]);
        assert_eq!(q.modified_after.as_deref(), Some("2026-12-06"));
        let (q, topic) = parse("yesterday", &today());
        assert_eq!((q.modified_after.as_deref(), q.modified_before.as_deref()), (Some("2026-12-08"), Some("2026-12-08")));
        assert_eq!(topic, "");
    }
}
