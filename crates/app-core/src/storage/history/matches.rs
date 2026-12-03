use std::{collections::HashMap, ops::Range, sync::Arc};

use regex::Regex;
use rusqlite::{Connection, Row, params_from_iter, types::Type};
use super_paste_format::{Formats, HistoryEntry, HistoryMatch, RecordId};
use tokio_util::sync::CancellationToken;

use crate::{Error, Result};
use super::{parse_sql_id, placeholders};

pub(super) fn read_matches(
    connection: &Connection,
    search: &str,
    entries: &[Arc<HistoryEntry>],
    cancel: &CancellationToken,
) -> Result<HashMap<RecordId, HistoryMatch>> {
    let mut matches = HashMap::new();
    if entries.is_empty() { return Ok(matches); }
    let Some(pattern) = highlight_pattern(search) else { return Ok(matches); };
    let mut pending = Vec::new();

    for entry in entries {
        if cancel.is_cancelled() { return Err(Error::Cancelled); }
        let excerpt = entry.excerpt.text.as_deref()
            .and_then(|text| find_match(&pattern, text, entry.truncated.contains(Formats::TEXT)));
        if let Some(excerpt) = excerpt {
            matches.insert(entry.id, excerpt);
        } else {
            pending.push(entry.id.to_string());
        }
    }
    if pending.is_empty() { return Ok(matches); }
    let sql = format!("SELECT record_id,text,ocr FROM payloads WHERE record_id IN ({})", placeholders(pending.len()));
    let mut payloads = connection.prepare(&sql)?;
    let mut rows = payloads.query(params_from_iter(pending))?;
    while let Some(row) = rows.next()? {
        if cancel.is_cancelled() { return Err(Error::Cancelled); }
        let mut matched = match_column(row, 1, &pattern)?;
        if matched.is_none() {
            matched = match_column(row, 2, &pattern)?;
        }
        if let Some(matched) = matched {
            let id = parse_sql_id(&row.get::<_, String>(0)?)?;
            matches.insert(id, matched);
        }
    }
    Ok(matches)
}

fn highlight_pattern(search: &str) -> Option<Regex> {
    if search.contains('\0') { return None; }
    let longest = search.split(['%', '_']).map(str::len).max()?;
    if longest == 0 { return None; }

    // SQLite already selected the rows. Mirror LIKE's wildcards and ASCII
    // case folding here to locate a literal inside an actual match.
    let mut pattern = String::from("(?s)");
    let mut start = 0;
    let mut captured = false;
    for (end, wildcard) in search.match_indices(['%', '_']).chain(std::iter::once((search.len(), ""))) {
        let literal = &search[start..end];
        if !literal.is_empty() {
            let capture = !captured && literal.len() == longest;
            if capture { pattern.push('('); }
            pattern.push_str("(?i-u:");
            pattern.push_str(&regex::escape(literal));
            pattern.push(')');
            if capture {
                pattern.push(')');
                captured = true;
            }
        }
        match wildcard {
            "%" if !pattern.ends_with(".*?") => pattern.push_str(".*?"),
            "_" => pattern.push('.'),
            _ => {},
        }
        start = end + wildcard.len();
    }
    match Regex::new(&pattern) {
        Ok(pattern) => Some(pattern),
        Err(_) => {
            tracing::debug!("当前搜索表达式无法生成命中片段");
            None
        },
    }
}

fn match_column(row: &Row<'_>, column: usize, pattern: &Regex) -> rusqlite::Result<Option<HistoryMatch>> {
    let text = row.get_ref(column)?.as_str_or_null()
        .map_err(|error| rusqlite::Error::FromSqlConversionFailure(column, Type::Text, Box::new(error)))?;
    Ok(text.and_then(|text| find_match(pattern, text, false)))
}

fn find_match(pattern: &Regex, source: &str, truncated: bool) -> Option<HistoryMatch> {
    let text = source.split_once('\0').map_or(source, |(before, _)| before);
    let matched = pattern.captures(text)?.get(1)?.range();
    Some(excerpt(text, matched, truncated && text.len() == source.len()))
}

fn excerpt(text: &str, matched: Range<usize>, truncated: bool) -> HistoryMatch {
    let before = &text[..matched.start];
    let start = before.char_indices().rev().nth(7).map_or(0, |(offset, _)| offset);
    let matched_end = text[matched.clone()].char_indices().nth(48).map_or(matched.end, |(offset, _)| matched.start + offset);
    let end = if matched_end < matched.end {
        matched_end
    } else {
        text[matched_end..].char_indices().nth(24).map_or(text.len(), |(offset, _)| matched_end + offset)
    };
    let one_line = |c: char| if c.is_whitespace() { ' ' } else { c };
    let mut display = String::new();
    if start > 0 { display.push('…'); }
    display.extend(text[start..matched.start].chars().map(one_line));
    let highlight_start = display.len();
    display.extend(text[matched.start..matched_end].chars().map(one_line));
    let highlight = highlight_start..display.len();
    display.extend(text[matched_end..end].chars().map(one_line));
    if end < text.len() || truncated { display.push('…'); }
    HistoryMatch { text: display.into(), highlight }
}
