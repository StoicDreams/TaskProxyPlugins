//! Small helpers shared by every page: params and form values, URL encoding, times, code blocks, and branch names.
use taskproxy_plugin_sdk::{ActionRequest, Map, Value, json};

/// A text param, or `""`. Numbers sent as JSON numbers are read as their digits.
pub fn param(params: &Map<String, Value>, name: &str) -> String {
    match params.get(name) {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// A form's text value, trimmed, or `""`.
pub fn form(request: &ActionRequest, name: &str) -> String {
    match request.form.get(name) {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// A form's text value as written, keeping its spacing, for bodies of markdown.
pub fn form_raw(request: &ActionRequest, name: &str) -> String {
    request
        .form
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// A checkbox's value: `true`, or the text Task Proxy may send for it.
pub fn form_bool(request: &ActionRequest, name: &str) -> bool {
    request
        .form
        .get(name)
        .is_some_and(|value| value == &json!(true) || value == "true" || value == "on")
}

/// A multiselect's values.
pub fn form_list(request: &ActionRequest, name: &str) -> Vec<String> {
    match request.form.get(name) {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .filter(|value| !value.is_empty())
            .collect(),
        Some(Value::String(text)) if !text.trim().is_empty() => text
            .split(',')
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// Params from pairs, leaving out empty values.
pub fn params(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs
        .iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (key.to_string(), json!(value)))
        .collect()
}

/// Encodes text for a URL path segment or query value.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{:02X}", byte)),
        }
    }
    out
}

/// Encodes a path in a repo, such as a workflow's file, keeping its slashes.
pub fn encode_path(path: &str) -> String {
    path.split('/').map(encode).collect::<Vec<_>>().join("/")
}

/// A number from a param, such as an issue's, or `None` when it is not one.
pub fn number(text: &str) -> Option<u64> {
    let text = text.trim().trim_start_matches('#');
    if text.is_empty() || text.len() > 12 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().filter(|n| *n > 0)
}

/// Text cut to `max` characters, showing up to 200 as a tooltip, as for a title in a table.
pub fn clip(text: impl Into<String>, max: usize) -> taskproxy_plugin_sdk::ui::Node {
    taskproxy_plugin_sdk::ui::Node::Clip {
        text: text.into(),
        max,
        tip: 200,
        action: None,
        always: false,
        muted: false,
        theme: String::new(),
    }
}

/// A value's text: a string, a number's digits, or `""`.
pub fn text(value: &Value, pointer: &str) -> String {
    match value.pointer(pointer) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

pub fn list<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Days since 1970-01-01 for a date, from Howard Hinnant's `days_from_civil`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Milliseconds since the Unix epoch for a time as GitHub writes it, such as `2026-11-11T16:42:00Z`.
pub fn parse_time(iso: &str) -> Option<u64> {
    let iso = iso.trim();
    let number = |from: usize, to: usize| iso.get(from..to)?.parse::<i64>().ok();
    if iso.len() < 19 || iso.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // GitHub answers in UTC, as `Z`; an offset such as +02:00 is taken off.
    let rest = &iso[19..];
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest.as_bytes().first() {
        Some(sign @ (b'+' | b'-')) if rest.len() >= 6 => {
            let hours: i64 = rest.get(1..3)?.parse().ok()?;
            let minutes: i64 = rest.get(4..6)?.parse().ok()?;
            let total = hours * 3600 + minutes * 60;
            if *sign == b'+' { total } else { -total }
        }
        _ => 0,
    };
    let seconds =
        days_from_civil(year, month, day) * 86400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(seconds).ok().map(|s| s * 1000)
}

fn plural(count: u64, word: &str) -> String {
    format!(
        "{} {}{} ago",
        count,
        word,
        if count == 1 { "" } else { "s" }
    )
}

/// How long ago a time was, such as `3 hours ago`, or its date after a month.
pub fn when(iso: &str, now_ms: u64) -> String {
    let Some(at) = parse_time(iso) else {
        return iso.to_string();
    };
    if at > now_ms {
        return iso.get(..10).unwrap_or(iso).to_string();
    }
    let seconds = (now_ms - at) / 1000;
    match seconds {
        0..60 => "just now".into(),
        60..3600 => plural(seconds / 60, "minute"),
        3600..86400 => plural(seconds / 3600, "hour"),
        86400..2_592_000 => plural(seconds / 86400, "day"),
        _ => iso.get(..10).unwrap_or(iso).to_string(),
    }
}

/// How long something took, such as `2m 5s`.
pub fn duration(from: &str, to: &str) -> String {
    match (parse_time(from), parse_time(to)) {
        (Some(from), Some(to)) if to >= from => {
            let seconds = (to - from) / 1000;
            if seconds >= 3600 {
                format!("{}h {}m", seconds / 3600, seconds % 3600 / 60)
            } else if seconds >= 60 {
                format!("{}m {}s", seconds / 60, seconds % 60)
            } else {
                format!("{}s", seconds)
            }
        }
        _ => String::new(),
    }
}

/// Text in a fenced code block, with a fence longer than any run of backticks in it, so it can't end early.
pub fn fence(text: &str, language: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!(
        "{}{}\n{}\n{}",
        fence,
        language,
        text.trim_end_matches('\n'),
        fence
    )
}

/// Lowercase words joined by dashes, with everything else dropped.
pub fn slug(text: &str) -> String {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// A branch for an issue, such as `12-fix-the-login`: its number, then its title's words, up to 40 characters.
pub fn branch_name(number: u64, title: &str) -> String {
    let mut name = number.to_string();
    for word in slug(title).split('-').filter(|word| !word.is_empty()) {
        if name.len() + 1 + word.len() > 40 {
            break;
        }
        name.push('-');
        name.push_str(word);
    }
    name
}

/// The issue number a branch starts with, such as 12 in `12-fix-the-login` or `feature/12-login`.
pub fn branch_issue(branch: &str) -> Option<u64> {
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let digits: String = last.chars().take_while(char::is_ascii_digit).collect();
    let rest = &last[digits.len()..];
    if digits.is_empty() || !(rest.is_empty() || rest.starts_with(['-', '_'])) {
        return None;
    }
    number(&digits)
}

/// Whether text can name a branch, tag, or commit, as git allows: no spaces, control characters, `..`, or any of
/// `~^:?*[\`, and not too long for a request.
pub fn valid_ref(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 250
        && !text.contains("..")
        && text
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && !"~^:?*[\\".contains(c))
}

/// A short, stable name for a secret, so storage can be kept per token without keeping the token. FNV-1a.
pub fn fingerprint(text: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

/// Ends a message with a full stop when it has none.
pub fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.is_empty() || text.ends_with(['.', '!', '?']) {
        text.to_string()
    } else {
        format!("{}.", text)
    }
}

/// The first `max` characters of text, with an ellipsis when it was cut.
pub fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_github_writes_them() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2026-11-11T16:42:00Z"), Some(1_794_415_320_000));
        assert_eq!(
            parse_time("2026-11-11T18:42:00+02:00"),
            parse_time("2026-11-11T16:42:00Z")
        );
        assert_eq!(
            parse_time("2026-11-11T16:42:00.1234567Z"),
            parse_time("2026-11-11T16:42:00Z")
        );
        assert_eq!(parse_time("yesterday"), None);
        let now = parse_time("2026-11-11T16:42:00Z").unwrap();
        assert_eq!(when("2026-11-11T16:41:30Z", now), "just now");
        assert_eq!(when("2026-11-11T16:37:00Z", now), "5 minutes ago");
        assert_eq!(when("2026-11-11T15:42:00Z", now), "1 hour ago");
        assert_eq!(when("2026-11-08T16:42:00Z", now), "3 days ago");
        assert_eq!(when("2026-08-01T10:00:00Z", now), "2026-08-01");
        assert_eq!(
            duration("2026-11-11T16:40:00Z", "2026-11-11T16:42:05Z"),
            "2m 5s"
        );
        assert_eq!(duration("2026-11-11T16:40:00Z", ""), "");
    }

    #[test]
    fn branch_names_come_from_issues_and_lead_back_to_them() {
        assert_eq!(branch_name(12, "Fix the login!"), "12-fix-the-login");
        let long = branch_name(
            7,
            "Make the dashboard refresh when a workflow run finishes on main",
        );
        assert!(long.len() <= 40, "{}", long);
        assert!(long.starts_with("7-make-the-dashboard"), "{}", long);
        assert_eq!(branch_issue("12-fix-the-login"), Some(12));
        assert_eq!(branch_issue("feature/12-login"), Some(12));
        assert_eq!(branch_issue("12"), Some(12));
        assert_eq!(branch_issue("main"), None);
        assert_eq!(branch_issue("2026q4-plan"), None);
        assert_eq!(branch_issue("v2-cleanup"), None);
    }

    #[test]
    fn code_blocks_outlast_the_backticks_inside() {
        assert_eq!(fence("ok", ""), "```\nok\n```");
        assert_eq!(fence("a ``` b\n", "text"), "````text\na ``` b\n````");
    }

    #[test]
    fn values_are_encoded_and_numbers_checked() {
        assert_eq!(encode("bug fix/ä"), "bug%20fix%2F%C3%A4");
        assert_eq!(
            encode_path(".github/workflows/ci.yml"),
            ".github/workflows/ci.yml"
        );
        assert_eq!(number("#12"), Some(12));
        assert_eq!(number("12; drop"), None);
        assert_eq!(number("0"), None);
        assert_eq!(sentence("Not Found"), "Not Found.");
        assert_eq!(cut("abcdef", 3), "abc…");
        assert_ne!(fingerprint("a"), fingerprint("b"));
        assert!(valid_ref("feature/12-x") && valid_ref("v2.4.0"));
        for bad in ["", "a b", "x..y", "a:b", "a\\b", "a\nb", "a?b"] {
            assert!(!valid_ref(bad), "{:?}", bad);
        }
    }
}
