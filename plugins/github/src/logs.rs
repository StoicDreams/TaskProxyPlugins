//! A job's log, as GitHub writes it: each line starts with a timestamp, each step starts with a `##[group]Run ...`
//! line, and errors are `##[error]` lines. The log is split into its steps, failed ones first, and searched.

/// One step's part of a log.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    pub title: String,
    /// Each line's number in the whole log, from 1, and its text without the timestamp or markers.
    pub lines: Vec<(usize, String)>,
    pub failed: bool,
}

/// A line without its timestamp, such as `2026-11-11T16:42:00.1234567Z `.
fn without_time(line: &str) -> &str {
    let bytes = line.as_bytes();
    if bytes.len() > 20
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[10] == b'T'
        && let Some(space) = line.find(' ')
        && line[..space].ends_with('Z')
    {
        return &line[space + 1..];
    }
    line
}

/// Text without terminal color codes, such as `\u{1b}[36;1m`.
fn without_colors(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A line as shown: `##[error]` becomes `Error: `, groups' markers go, and a command shows as `$ ...`. `None` for a
/// line that only ends a group.
pub fn clean(line: &str) -> Option<String> {
    let line = without_time(line.trim_end_matches('\r'));
    if line.starts_with("##[endgroup]") {
        return None;
    }
    for (marker, shown) in [
        ("##[group]", ""),
        ("##[error]", "Error: "),
        ("##[warning]", "Warning: "),
        ("##[notice]", "Notice: "),
        ("##[debug]", "Debug: "),
        ("##[command]", "$ "),
        ("##[section]", ""),
    ] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(format!("{}{}", shown, without_colors(rest)));
        }
    }
    Some(without_colors(line))
}

/// The most steps a log is split into. A job has far fewer, and what a step prints can start a group named like a
/// step, so past this a log's lines stay in its last step rather than become a part of the page each.
const MOST_SECTIONS: usize = 200;

/// The log split into its steps: a step starts at a `##[group]Run` line outside any group, or at `Post job cleanup.`,
/// and what comes before the first is `Set up job`. Groups inside a step stay in it.
pub fn parse(log: &str) -> Vec<Section> {
    let mut sections = vec![Section {
        title: "Set up job".into(),
        lines: Vec::new(),
        failed: false,
    }];
    let mut depth = 0usize;
    for (index, raw) in log.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = without_time(raw.trim_end_matches('\r'));
        if let Some(title) = line.strip_prefix("##[group]") {
            if depth == 0 && title.starts_with("Run ") && sections.len() < MOST_SECTIONS {
                sections.push(Section {
                    title: title.to_string(),
                    lines: Vec::new(),
                    failed: false,
                });
            }
            depth += 1;
        } else if line.starts_with("##[endgroup]") {
            depth = depth.saturating_sub(1);
        } else if depth == 0 && line == "Post job cleanup." && sections.len() < MOST_SECTIONS {
            sections.push(Section {
                title: "Post job cleanup".into(),
                lines: Vec::new(),
                failed: false,
            });
        }
        let section = sections.last_mut().expect("there is always a section");
        if line.starts_with("##[error]") {
            section.failed = true;
        }
        if let Some(text) = clean(raw) {
            section.lines.push((index + 1, text));
        }
    }
    if sections[0].lines.is_empty() && sections.len() > 1 {
        sections.remove(0);
    }
    sections
}

/// The sections, failed ones first, each keeping its place among the others.
pub fn failed_first(sections: &[Section]) -> Vec<&Section> {
    let mut ordered: Vec<&Section> = sections.iter().filter(|section| section.failed).collect();
    ordered.extend(sections.iter().filter(|section| !section.failed));
    ordered
}

/// The lines of each section that contain the words searched for, ignoring case, leaving out sections without any.
pub fn search<'a>(
    sections: &'a [Section],
    query: &str,
) -> Vec<(&'a Section, Vec<&'a (usize, String)>)> {
    let query = query.trim().to_lowercase();
    failed_first(sections)
        .into_iter()
        .filter_map(|section| {
            let found: Vec<&(usize, String)> = section
                .lines
                .iter()
                .filter(|(_, text)| text.to_lowercase().contains(&query))
                .collect();
            (!found.is_empty()).then_some((section, found))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "\u{feff}2026-11-11T10:00:00.0000000Z Current runner version: '2.320.0'\n\
2026-11-11T10:00:00.1000000Z Operating System\n\
2026-11-11T10:00:01.0000000Z ##[group]Run actions/checkout@v4\n\
2026-11-11T10:00:01.1000000Z with:\n\
2026-11-11T10:00:01.1000000Z   repository: acme/app\n\
2026-11-11T10:00:01.2000000Z ##[endgroup]\n\
2026-11-11T10:00:01.3000000Z Syncing repository: acme/app\n\
2026-11-11T10:00:01.4000000Z ##[group]Getting Git version info\n\
2026-11-11T10:00:01.5000000Z git version 2.47.0\n\
2026-11-11T10:00:01.6000000Z ##[endgroup]\n\
2026-11-11T10:00:02.0000000Z ##[group]Run cargo test\n\
2026-11-11T10:00:02.1000000Z \u{1b}[36;1mcargo test\u{1b}[0m\n\
2026-11-11T10:00:02.2000000Z ##[endgroup]\n\
2026-11-11T10:00:30.0000000Z test login::times_out ... FAILED\n\
2026-11-11T10:00:30.1000000Z thread 'login::times_out' panicked at src/login.rs:42\n\
2026-11-11T10:00:31.0000000Z ##[error]Process completed with exit code 101.\n\
2026-11-11T10:00:32.0000000Z Post job cleanup.\n\
2026-11-11T10:00:32.1000000Z Cleaning up orphan processes\n";

    #[test]
    fn a_log_splits_into_its_steps_with_failed_ones_marked() {
        let sections = parse(LOG);
        let titles: Vec<&str> = sections
            .iter()
            .map(|section| section.title.as_str())
            .collect();
        assert_eq!(
            titles,
            vec![
                "Set up job",
                "Run actions/checkout@v4",
                "Run cargo test",
                "Post job cleanup"
            ]
        );
        assert_eq!(
            sections[0].lines[0],
            (1, "Current runner version: '2.320.0'".to_string())
        );
        // A group inside a step stays in it, and group markers go.
        assert!(
            sections[1]
                .lines
                .iter()
                .any(|(_, text)| text == "Getting Git version info")
        );
        assert!(
            sections[1]
                .lines
                .iter()
                .any(|(_, text)| text == "git version 2.47.0")
        );
        assert!(
            !sections
                .iter()
                .flat_map(|s| &s.lines)
                .any(|(_, text)| text.contains("##["))
        );
        assert!(sections[2].failed && !sections[1].failed);
        assert!(
            sections[2]
                .lines
                .iter()
                .any(|(_, text)| text == "cargo test"),
            "colors are taken out"
        );
        assert_eq!(
            sections[2].lines.last().unwrap(),
            &(
                16,
                "Error: Process completed with exit code 101.".to_string()
            )
        );
        assert_eq!(failed_first(&sections)[0].title, "Run cargo test");
    }

    #[test]
    fn searching_finds_lines_in_any_step_failed_first() {
        let sections = parse(LOG);
        let found = search(&sections, "  LOGIN ");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.title, "Run cargo test");
        let lines: Vec<usize> = found[0].1.iter().map(|(n, _)| *n).collect();
        assert_eq!(lines, vec![14, 15]);
        let everywhere = search(&sections, "acme/app");
        assert_eq!(everywhere[0].0.title, "Run actions/checkout@v4");
        assert!(search(&sections, "nothing like this").is_empty());
    }

    /// A step that prints groups named like steps, thousands of them, doesn't make a part of the page for each: the
    /// log has a fixed number of steps at most, and every line is still in one of them.
    #[test]
    fn a_log_that_starts_steps_without_end_has_a_fixed_number_of_them() {
        let mut log = String::new();
        for n in 0..5_000 {
            log.push_str(&format!("##[group]Run step {n}\nline {n}\n##[endgroup]\n"));
        }
        let sections = parse(&log);
        assert!(sections.len() <= MOST_SECTIONS, "{}", sections.len());
        assert_eq!(
            sections
                .iter()
                .map(|section| section.lines.len())
                .sum::<usize>(),
            10_000,
            "each group's title and line are kept"
        );
        assert_eq!(
            sections.last().unwrap().lines.last().unwrap(),
            &(14_999, "line 4999".to_string())
        );
    }

    #[test]
    fn lines_without_timestamps_are_kept_as_they_are() {
        assert_eq!(clean("plain text"), Some("plain text".to_string()));
        assert_eq!(
            clean("2026-11-11T10:00:00Z ##[warning]Old node"),
            Some("Warning: Old node".to_string())
        );
        assert_eq!(clean("##[endgroup]"), None);
        assert_eq!(parse("").len(), 1);
    }
}
