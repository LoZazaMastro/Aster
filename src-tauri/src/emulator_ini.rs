use std::ops::Range;

fn names_match(left: &str, right: &str, exact: bool) -> bool {
    if exact { left == right } else { left.eq_ignore_ascii_case(right) }
}

fn header(line: &str) -> Option<&str> {
    let line = line.trim_start_matches('\u{feff}');
    line.trim().strip_prefix('[')?.split_once(']').map(|(name, _)| name.trim())
}

fn section(text: &str, name: &str, exact: bool) -> Option<Range<usize>> {
    let mut start = None;
    let mut end = text.len();
    let mut cursor = 0;
    for line in text.split_inclusive('\n') {
        let next = cursor + line.len();
        if let Some(header) = header(line) {
            if start.is_some() && end == text.len() {
                end = cursor;
            }
            if names_match(header, name, exact) {
                if start.is_some() { return None; }
                start = Some(next);
            }
        }
        cursor = next;
    }
    start.map(|start| start..end)
}

fn setting(text: &str, range: &Range<usize>, name: &str, exact: bool) -> Option<Range<usize>> {
    let mut value = None;
    let mut cursor = range.start;
    for line in text[range.clone()].split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        if let Some((key, raw)) = content.split_once('=') {
            if names_match(key.trim(), name, exact) {
                if value.is_some() { return None; }
                let raw_start = cursor + content.len() - raw.len();
                let trimmed = raw.trim_start();
                let start = raw_start + raw.len() - trimmed.len();
                let trimmed = trimmed.trim_end();
                let token = if exact { without_inline_comment(trimmed) } else { trimmed };
                value = Some(start..start + token.len());
            }
        }
        cursor += line.len();
    }
    value
}

fn without_inline_comment(value: &str) -> &str {
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') { return value; }
    value.split(['#', ';']).next().unwrap_or_default().trim_end()
}

pub(super) fn set(text: &mut String, group: &str, key: &str, value: &str) -> Option<()> {
    set_with_case(text, group, key, value, false)
}

fn set_with_case(text: &mut String, group: &str, key: &str, value: &str, exact: bool) -> Option<()> {
    let range = section(text, group, exact)?;
    if let Some(span) = setting(text, &range, key, exact) {
        text.replace_range(span, value);
        return Some(());
    }
    if setting_is_declared(text, &range, key, exact) { return None; }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let prefix = if text[..range.start].ends_with('\n') { "" } else { newline };
    text.insert_str(range.start, &format!("{prefix}{key} = {value}{newline}"));
    Some(())
}

fn setting_is_declared(text: &str, range: &Range<usize>, key: &str, exact: bool) -> bool {
    text[range.clone()].lines().any(|line|
        line.split_once('=').is_some_and(|(name, _)| names_match(name.trim(), key, exact)))
}

pub(crate) fn optional_windows_value<'a>(text: &'a str, group: &str, key: &str) -> Option<Option<&'a str>> {
    optional_value(text, group, key, false)
}

pub(crate) fn optional_exact_value<'a>(text: &'a str, group: &str, key: &str) -> Option<Option<&'a str>> {
    optional_value(text, group, key, true)
}

fn optional_value<'a>(text: &'a str, group: &str, key: &str, exact: bool) -> Option<Option<&'a str>> {
    let Some(range) = section(text, group, exact) else {
        return (!group_is_declared(text, group, exact)).then_some(None);
    };
    if let Some(span) = setting(text, &range, key, exact) {
        return Some(Some(&text[span]));
    }
    (!setting_is_declared(text, &range, key, exact)).then_some(None)
}

pub(crate) fn clear_windows(text: &mut String, group: &str, key: &str) -> Option<()> {
    clear(text, group, key, false)
}

pub(super) fn clear_exact(text: &mut String, group: &str, key: &str) -> Option<()> {
    clear(text, group, key, true)
}

fn clear(text: &mut String, group: &str, key: &str, exact: bool) -> Option<()> {
    let Some(range) = section(text, group, exact) else {
        return (!group_is_declared(text, group, exact)).then_some(());
    };
    if let Some(span) = setting(text, &range, key, exact) {
        let start = text[range.start..span.start].rfind('\n').map_or(range.start, |index| range.start + index + 1);
        let end = text[span.end..range.end].find('\n').map_or(range.end, |index| span.end + index + 1);
        text.replace_range(start..end, "");
        return Some(());
    }
    (!setting_is_declared(text, &range, key, exact)).then_some(())
}

pub(super) fn exact_section_entries<'a>(text: &'a str, group: &str) -> Option<Vec<(&'a str, &'a str)>> {
    let Some(range) = section(text, group, true) else {
        return (!group_is_declared(text, group, true)).then(Vec::new);
    };
    let mut entries = Vec::new();
    for line in text[range].lines() {
        if line.trim_start().starts_with(['#', ';']) { continue; }
        if let Some((key, raw)) = line.split_once('=') {
            entries.push((key.trim(), without_inline_comment(raw.trim())));
        }
    }
    entries.sort_unstable();
    Some(entries)
}

pub(super) fn value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let range = section(text, group, false)?;
    setting(text, &range, key, false).map(|range| &text[range])
}

pub(crate) fn exact_value<'a>(text: &'a str, group: &str, key: &str) -> Option<&'a str> {
    let range = section(text, group, true)?;
    let token = &text[setting(text, &range, key, true)?];
    Some(token.strip_prefix('"').and_then(|inner| inner.strip_suffix('"')).unwrap_or(token))
}

pub(super) fn set_or_add(text: &mut String, group: &str, key: &str, value: &str) -> Option<()> {
    set_or_add_with_case(text, group, key, value, true)
}

pub(crate) fn set_exact_filename(text: &mut String, group: &str, key: &str, filename: &str) -> Option<()> {
    if !filename.contains(['#', ';']) {
        return set_or_add(text, group, key, filename);
    }
    let quoted = format!("\"{filename}\"");
    if let Some(span) = section(text, group, true).and_then(|range| setting(text, &range, key, true)) {
        let suffix = text[span.end..].split('\n').next()?.trim_end_matches('\r');
        let comment = suffix.trim_start();
        if comment.starts_with(['#', ';']) {
            // DuckStation recognizes quotes only when they enclose the entire value.
            let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let replacement = format!("{quoted}{newline}{comment}");
            text.replace_range(span.start..span.end + suffix.len(), &replacement);
            return Some(());
        }
    }
    set_or_add(text, group, key, &quoted)
}

pub(crate) fn set_or_add_windows(text: &mut String, group: &str, key: &str, value: &str) -> Option<()> {
    set_or_add_with_case(text, group, key, value, false)
}

fn set_or_add_with_case(text: &mut String, group: &str, key: &str, value: &str, exact: bool) -> Option<()> {
    if section(text, group, exact).is_some() {
        return set_with_case(text, group, key, value, exact);
    }
    if group_is_declared(text, group, exact) { return None; }
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    if !text.is_empty() && !text.ends_with('\n') { text.push_str(newline); }
    text.push_str(&format!("{newline}[{group}]{newline}{key} = {value}{newline}"));
    Some(())
}

fn group_is_declared(text: &str, group: &str, exact: bool) -> bool {
    text.lines().any(|line| header(line).is_some_and(|name| names_match(name, group, exact)))
}
