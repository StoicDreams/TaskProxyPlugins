//! Jira stores rich text, such as descriptions and comments, in the Atlassian Document Format. Task Proxy shows
//! markdown, so documents are turned into markdown to read, and the markdown a user types is turned into a document.
use taskproxy_plugin_sdk::{Value, json};

/// A document as markdown. Anything this does not know is shown by its text.
pub fn to_markdown(doc: &Value) -> String {
    let mut out = String::new();
    blocks(doc.get("content"), &mut out, "");
    out.trim().to_string()
}

/// The name an image in a document is shown by, as `![alt](media-0)`.
pub fn media_name(index: usize) -> String {
    format!("media-{}", index)
}

/// Numbers each `media` node in document order, as `media_name` names them.
fn number_media(node: &mut Value, next: &mut usize) {
    if node.get("type").and_then(Value::as_str) == Some("media")
        && let Some(object) = node.as_object_mut()
    {
        let attrs = object.entry("attrs").or_insert_with(|| json!({}));
        if let Some(attrs) = attrs.as_object_mut() {
            attrs.insert(MEDIA_INDEX.into(), json!(*next));
        }
        *next += 1;
    }
    if let Some(content) = node.get_mut("content").and_then(Value::as_array_mut) {
        for child in content {
            number_media(child, next);
        }
    }
}

const MEDIA_INDEX: &str = "__taskProxyMedia";

/// A document as markdown, with each image as `![name](media-N)`, so the images can be shown, and kept when the
/// markdown is saved with `from_markdown_keeping_original`. Returns the markdown and each image's name in its document,
/// in order: its alt text, or its file name.
pub fn to_markdown_with_media(doc: &Value) -> (String, Vec<String>) {
    let mut numbered = doc.clone();
    number_media(&mut numbered, &mut 0);
    let names = media_nodes(doc)
        .iter()
        .map(|media| {
            let alt = attr_str(media, "alt");
            if alt.is_empty() {
                "image".to_string()
            } else {
                alt.to_string()
            }
        })
        .collect();
    (to_markdown(&numbered), names)
}

/// Every `media` node in a document, in order.
pub fn media_nodes(doc: &Value) -> Vec<&Value> {
    fn walk<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
        if node.get("type").and_then(Value::as_str) == Some("media") {
            out.push(node);
        }
        for child in children(node) {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(doc, &mut out);
    out
}

/// Which of the document's blocks holds each image, such as a `mediaSingle`, by image number.
fn media_blocks(doc: &Value) -> Vec<usize> {
    let mut out = Vec::new();
    for (at, block) in children(doc).iter().enumerate() {
        out.extend(std::iter::repeat_n(at, media_nodes(block).len()));
    }
    out
}

/// Markdown as a document, with each `![name](media-N)` on a line of its own put back as the image it was in
/// `original`, and each mention and status label as it was, so editing a description keeps them.
pub fn from_markdown_keeping_original(markdown: &str, original: &Value) -> Value {
    let mut doc = from_markdown(markdown);
    let mut labels = Vec::new();
    let mut code = Vec::new();
    labels_in(original, &mut labels, &mut code);
    labels.retain(|(text, _)| !code.contains(text));
    if !labels.is_empty() {
        put_back_labels(&mut doc, &labels);
    }
    let blocks = children(original);
    let kept = media_blocks(original);
    if kept.is_empty() {
        return doc;
    }
    let mut used = vec![false; blocks.len()];
    if let Some(content) = doc.get_mut("content").and_then(Value::as_array_mut) {
        for block in content.iter_mut() {
            if block.get("type").and_then(Value::as_str) != Some("paragraph") {
                continue;
            }
            let text: String = children(block)
                .iter()
                .filter_map(|node| node.get("text").and_then(Value::as_str))
                .collect();
            // A block with several images is put back once, for the first of them the markdown names.
            if let Some(index) = image_reference(text.trim())
                && let Some(&at) = kept.get(index)
                && !used[at]
            {
                used[at] = true;
                *block = blocks[at].clone();
            }
        }
    }
    doc
}

/// The mentions and status labels in a document, each by the text `to_markdown` writes as code for it, and the text it
/// has that is code itself.
fn labels_in<'a>(node: &'a Value, labels: &mut Vec<(String, &'a Value)>, code: &mut Vec<String>) {
    match node.get("type").and_then(Value::as_str) {
        Some("mention") => labels.push((mention_text(node), node)),
        Some("status") => labels.push((label_text(attr_str(node, "text")), node)),
        Some("text") if is_code(node) => {
            code.push(node["text"].as_str().unwrap_or("").to_string());
        }
        _ => {}
    }
    for child in children(node) {
        labels_in(child, labels, code);
    }
}

fn is_code(node: &Value) -> bool {
    node.get("marks")
        .and_then(Value::as_array)
        .is_some_and(|marks| marks.iter().any(|mark| mark["type"] == "code"))
}

fn put_back_labels(node: &mut Value, labels: &[(String, &Value)]) {
    if is_code(node) {
        let text = node.get("text").and_then(Value::as_str).unwrap_or("");
        if let Some((_, label)) = labels.iter().find(|(name, _)| name == text) {
            *node = (*label).clone();
        }
        return;
    }
    if let Some(content) = node.get_mut("content").and_then(Value::as_array_mut) {
        for child in content {
            put_back_labels(child, labels);
        }
    }
}

/// Text as it can be written between backticks.
fn label_text(text: &str) -> String {
    text.replace('`', "'")
}

/// A mention as it's shown: `@` and the person's name.
fn mention_text(node: &Value) -> String {
    let name = attr_str(node, "text").trim_start_matches('@');
    label_text(&format!(
        "@{}",
        if name.is_empty() { "someone" } else { name }
    ))
}

/// `N` from `![anything](media-N)`.
fn image_reference(text: &str) -> Option<usize> {
    let inner = text.strip_prefix("![")?.strip_suffix(')')?;
    let (_, target) = inner.split_once("](")?;
    target.strip_prefix("media-")?.parse().ok()
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn attr<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node.get("attrs").and_then(|attrs| attrs.get(name))
}

fn attr_str<'a>(node: &'a Value, name: &str) -> &'a str {
    attr(node, name).and_then(Value::as_str).unwrap_or("")
}

/// Block nodes, each followed by a blank line, with `prefix` before every line (for quotes and list items).
fn blocks(content: Option<&Value>, out: &mut String, prefix: &str) {
    let Some(list) = content.and_then(Value::as_array) else {
        return;
    };
    for node in list {
        let mut text = String::new();
        block(node, &mut text);
        let text = text.trim_end();
        if text.is_empty() {
            continue;
        }
        for line in text.lines() {
            out.push_str(prefix);
            out.push_str(line);
            out.push('\n');
        }
        out.push_str(prefix.trim_end());
        out.push('\n');
    }
}

fn block(node: &Value, out: &mut String) {
    match node.get("type").and_then(Value::as_str).unwrap_or("") {
        "paragraph" => out.push_str(&inline(children(node))),
        "heading" => {
            let level = attr(node, "level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6) as usize;
            out.push_str(&format!("{} {}", "#".repeat(level), inline(children(node))));
        }
        "bulletList" | "orderedList" | "taskList" => list(node, out),
        "codeBlock" => {
            let code: String = children(node)
                .iter()
                .filter_map(|text| text.get("text").and_then(Value::as_str))
                .collect();
            out.push_str(&format!(
                "```{}\n{}\n```",
                attr_str(node, "language"),
                code.trim_end()
            ));
        }
        "blockquote" | "panel" => blocks(node.get("content"), out, "> "),
        "rule" => out.push_str("---"),
        "table" => table(node, out),
        "expand" | "nestedExpand" => {
            let title = attr_str(node, "title");
            if !title.is_empty() {
                out.push_str(&format!("**{}**\n\n", title));
            }
            blocks(node.get("content"), out, "");
        }
        "mediaSingle" | "mediaGroup" | "media" => {
            let media = media_nodes(node);
            let numbered: Vec<String> = media
                .iter()
                .filter_map(|media| {
                    let index = attr(media, MEDIA_INDEX)?.as_u64()?;
                    let alt = attr_str(media, "alt");
                    Some(format!(
                        "![{}]({})",
                        if alt.is_empty() { "image" } else { alt },
                        media_name(index as usize)
                    ))
                })
                .collect();
            if numbered.is_empty() {
                out.push_str("*(attachment)*");
            } else {
                out.push_str(&numbered.join("\n\n"));
            }
        }
        "blockCard" | "embedCard" => out.push_str(&card(attr_str(node, "url"))),
        _ if node.get("content").is_some() => blocks(node.get("content"), out, ""),
        _ => out.push_str(&inline(std::slice::from_ref(node))),
    }
}

fn list(node: &Value, out: &mut String) {
    let ordered = node.get("type").and_then(Value::as_str) == Some("orderedList");
    let start = attr(node, "order").and_then(Value::as_u64).unwrap_or(1);
    for (index, item) in children(node).iter().enumerate() {
        let marker = match item.get("type").and_then(Value::as_str) {
            Some("taskItem") => {
                if attr_str(item, "state") == "DONE" {
                    "- [x] ".to_string()
                } else {
                    "- [ ] ".to_string()
                }
            }
            _ if ordered => format!("{}. ", start + index as u64),
            _ => "- ".to_string(),
        };
        let mut body = String::new();
        if item.get("type").and_then(Value::as_str) == Some("taskItem") {
            body.push_str(&inline(children(item)));
        } else {
            for child in children(item) {
                let mut text = String::new();
                block(child, &mut text);
                if !body.is_empty() {
                    body.push('\n');
                }
                body.push_str(text.trim_end());
            }
        }
        let indent = " ".repeat(marker.len());
        for (line_index, line) in body.lines().enumerate() {
            if line_index == 0 {
                out.push_str(&marker);
            } else if !line.is_empty() {
                out.push_str(&indent);
            }
            out.push_str(line);
            out.push('\n');
        }
    }
}

fn table(node: &Value, out: &mut String) {
    let rows: Vec<Vec<String>> = children(node)
        .iter()
        .map(|row| {
            children(row)
                .iter()
                .map(|cell| {
                    let mut text = String::new();
                    blocks(cell.get("content"), &mut text, "");
                    text.split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .replace('|', "\\|")
                })
                .collect()
        })
        .collect();
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return;
    }
    for (index, row) in rows.iter().enumerate() {
        let mut cells = row.clone();
        cells.resize(width, String::new());
        out.push_str(&format!("| {} |\n", cells.join(" | ")));
        if index == 0 {
            out.push_str(&format!("|{}\n", " --- |".repeat(width)));
        }
    }
}

fn inline(nodes: &[Value]) -> String {
    let mut out = String::new();
    for node in nodes {
        match node.get("type").and_then(Value::as_str).unwrap_or("") {
            "text" => {
                let mut text = node
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let marks = node
                    .get("marks")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut link = None;
                for mark in &marks {
                    match mark.get("type").and_then(Value::as_str).unwrap_or("") {
                        "code" => text = format!("`{}`", text),
                        "strong" => text = format!("**{}**", text),
                        "em" => text = format!("*{}*", text),
                        "strike" => text = format!("~~{}~~", text),
                        // Any other kind of address, such as `javascript:`, is left out, and its text shown.
                        "link" => {
                            link = Some(attr_str(mark, "href")).filter(|href| is_web_address(href))
                        }
                        _ => {}
                    }
                }
                match link {
                    Some(href) => out.push_str(&format!("[{}]({})", text, href)),
                    None => out.push_str(&text),
                }
            }
            "hardBreak" => out.push_str("  \n"),
            // (As code, which is drawn as a tag, so it isn't taken for bold text or a comment's author)
            "mention" => out.push_str(&format!("`{}`", mention_text(node))),
            "emoji" => {
                let text = attr_str(node, "text");
                out.push_str(if text.is_empty() {
                    attr_str(node, "shortName")
                } else {
                    text
                });
            }
            "inlineCard" => out.push_str(&card(attr_str(node, "url"))),
            "status" => out.push_str(&format!("`{}`", label_text(attr_str(node, "text")))),
            "date" => out.push_str(&format_timestamp(attr_str(node, "timestamp"))),
            _ => out.push_str(&inline(children(node))),
        }
    }
    out
}

/// Whether a document's address is one a link may go to: a web page, or an email address.
fn is_web_address(href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
        && !href.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// A card's address as a link, or as text when it isn't a web address.
fn card(url: &str) -> String {
    if is_web_address(url) && !url.contains(['<', '>']) {
        format!("<{}>", url)
    } else {
        format!("`{}`", url.replace('`', "'"))
    }
}

/// A date node's timestamp, in milliseconds, as YYYY-MM-DD.
fn format_timestamp(millis: &str) -> String {
    let Ok(millis) = millis.parse::<i64>() else {
        return millis.to_string();
    };
    let days = millis.div_euclid(86_400_000);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{:04}-{:02}-{:02}", year, month, day)
}

/// Markdown as typed in a comment or description, as a document. Covers paragraphs, headings, lists, quotes,
/// code blocks, rules, and inline bold, italics, code, and links.
pub fn from_markdown(markdown: &str) -> Value {
    blocks_from(markdown, 0)
}

/// Quotes inside quotes are read this deep, and any deeper stay text, so a line of nothing but `> > > ...` can't
/// nest without end.
const MOST_QUOTES: usize = 16;

/// The document for markdown that is `depth` quotes deep.
fn blocks_from(markdown: &str, depth: usize) -> Value {
    let quotes = depth < MOST_QUOTES;
    let lines: Vec<&str> = markdown.lines().collect();
    let mut content = Vec::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if let Some(language) = trimmed.strip_prefix("```") {
            let mut code = Vec::new();
            index += 1;
            while index < lines.len() && !lines[index].trim().starts_with("```") {
                code.push(lines[index]);
                index += 1;
            }
            index += 1;
            let mut node = json!({ "type": "codeBlock", "content": [{ "type": "text", "text": code.join("\n") }] });
            if !language.trim().is_empty() {
                node["attrs"] = json!({ "language": language.trim() });
            }
            if code.is_empty() {
                node["content"] = json!([]);
            }
            content.push(node);
            continue;
        }
        if let Some(level) = heading_level(trimmed) {
            let text = trimmed[level..].trim();
            content.push(json!({ "type": "heading", "attrs": { "level": level }, "content": inline_nodes(text) }));
            index += 1;
            continue;
        }
        if trimmed == "---" || trimmed == "***" {
            content.push(json!({ "type": "rule" }));
            index += 1;
            continue;
        }
        // A quote is any line starting with `>`, with or without a space after it, as the paragraph below ends at one.
        if quotes && trimmed.starts_with('>') {
            let mut quoted = Vec::new();
            while index < lines.len() && lines[index].trim().starts_with('>') {
                quoted.push(lines[index].trim().trim_start_matches('>').trim_start());
                index += 1;
            }
            let inner = blocks_from(&quoted.join("\n"), depth + 1);
            content.push(json!({ "type": "blockquote", "content": inner["content"] }));
            continue;
        }
        if let Some((ordered, _)) = list_item(trimmed) {
            let mut items = Vec::new();
            while index < lines.len() {
                match list_item(lines[index].trim()) {
                    Some((item_ordered, text)) if item_ordered == ordered => {
                        items.push(json!({ "type": "listItem", "content": [
                            { "type": "paragraph", "content": inline_nodes(text) }
                        ] }));
                        index += 1;
                    }
                    _ => break,
                }
            }
            let kind = if ordered { "orderedList" } else { "bulletList" };
            content.push(json!({ "type": kind, "content": items }));
            continue;
        }
        let mut paragraph = Vec::new();
        while index < lines.len() {
            let current = lines[index].trim();
            if current.is_empty()
                || current.starts_with("```")
                || heading_level(current).is_some()
                || list_item(current).is_some()
                || (quotes && current.starts_with('>'))
            {
                break;
            }
            paragraph.push(current);
            index += 1;
        }
        let mut nodes = Vec::new();
        for (line_index, text) in paragraph.iter().enumerate() {
            if line_index > 0 {
                nodes.push(json!({ "type": "hardBreak" }));
            }
            nodes.extend(inline_nodes(text));
        }
        content.push(json!({ "type": "paragraph", "content": nodes }));
    }
    json!({ "type": "doc", "version": 1, "content": content })
}

/// Markdown as a document, with each `@Name` the user picked from suggestions as a mention of that person.
/// `mentions` maps the text written, such as `@Sam Lee`, to the person's account id.
pub fn from_markdown_with_mentions(markdown: &str, mentions: &[(String, String)]) -> Value {
    let mut doc = from_markdown(markdown);
    // Longer names first, so `@Sam Lee` wins over `@Sam`.
    let mut names: Vec<&(String, String)> = mentions
        .iter()
        .filter(|(text, id)| text.len() > 1 && !id.is_empty())
        .collect();
    names.sort_by_key(|(text, _)| std::cmp::Reverse(text.len()));
    if !names.is_empty() {
        mention_in(&mut doc, &names);
    }
    doc
}

fn mention_in(node: &mut Value, names: &[&(String, String)]) {
    let Some(content) = node.get_mut("content").and_then(Value::as_array_mut) else {
        return;
    };
    let mut out = Vec::with_capacity(content.len());
    for mut child in content.drain(..) {
        let plain_text = child.get("type").and_then(Value::as_str) == Some("text")
            && child.get("marks").is_none();
        if !plain_text {
            mention_in(&mut child, names);
            out.push(child);
            continue;
        }
        let text = child["text"].as_str().unwrap_or("").to_string();
        let mut rest = text.as_str();
        let mut plain = String::new();
        while !rest.is_empty() {
            let found = names.iter().find(|(name, _)| {
                rest.starts_with(name.as_str())
                    && !rest[name.len()..]
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_alphanumeric())
            });
            if let Some((name, id)) = found {
                if !plain.is_empty() {
                    out.push(json!({ "type": "text", "text": std::mem::take(&mut plain) }));
                }
                out.push(json!({ "type": "mention", "attrs": { "id": id, "text": name } }));
                rest = &rest[name.len()..];
            } else {
                let next = rest.chars().next().unwrap();
                plain.push(next);
                rest = &rest[next.len_utf8()..];
            }
        }
        if !plain.is_empty() {
            out.push(json!({ "type": "text", "text": plain }));
        }
    }
    *content = out;
}

fn heading_level(line: &str) -> Option<usize> {
    let level = line.chars().take_while(|c| *c == '#').count();
    ((1..=6).contains(&level) && line[level..].starts_with(' ')).then_some(level)
}

/// `(ordered, text)` for `- item`, `* item`, or `1. item`.
fn list_item(line: &str) -> Option<(bool, &str)> {
    if let Some(text) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
        return Some((false, text));
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        return line[digits..].strip_prefix(". ").map(|text| (true, text));
    }
    None
}

/// A `_` or `*` that can end italics: right after a word, and for `_`, not inside one.
const ENDS_UNDERSCORE: &str = "_ ending italics";
const ENDS_STAR: &str = "* ending italics";

/// Whether the `_` or `*` at `at` can start italics. One followed by a space can't, as in `2 * 3`, and a `_` inside a
/// name can't, as in `client_status_dates` (2026-12-23: a comment's names lost their underscores in Jira).
fn starts_italics(text: &str, at: usize, mark: char) -> bool {
    let after = text[at + 1..].chars().next();
    let before = text[..at].chars().next_back();
    after.is_some_and(|c| !c.is_whitespace() && c != mark)
        && (mark != '_' || !before.is_some_and(|c| c.is_alphanumeric() || c == '_'))
}

/// Where the first `_` or `*` that can end italics is in `text` from `from`.
fn italics_end(text: &str, from: usize, mark: char) -> Option<usize> {
    let mut before = text[..from].chars().next_back();
    let mut rest = text[from..].char_indices().peekable();
    while let Some((at, c)) = rest.next() {
        if c == mark && before.is_some_and(|c| !c.is_whitespace()) {
            let after = rest.peek().map(|(_, c)| *c);
            if mark != '_' || !after.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                return Some(from + at);
            }
        }
        before = Some(c);
    }
    None
}

/// Where each of a line's marks is next found, so the line is read once for each kind of mark however many it has.
struct Marks<'a> {
    text: &'a str,
    /// Each mark looked for so far, with where it was last found: `None` once there are no more of it.
    seen: Vec<(&'static str, Option<usize>)>,
}

impl Marks<'_> {
    /// Where `mark` next starts at or after `from`. Each mark is asked for from further along every time.
    fn next(&mut self, mark: &'static str, from: usize) -> Option<usize> {
        let known = self.seen.iter().position(|(seen, _)| *seen == mark);
        if let Some(known) = known {
            match self.seen[known].1 {
                None => return None,
                Some(at) if at >= from => return Some(at),
                Some(_) => {}
            }
        }
        let found = match mark {
            ENDS_UNDERSCORE => italics_end(self.text, from, '_'),
            ENDS_STAR => italics_end(self.text, from, '*'),
            _ => self
                .text
                .get(from..)
                .and_then(|rest| rest.find(mark))
                .map(|at| at + from),
        };
        match known {
            Some(known) => self.seen[known].1 = found,
            None => self.seen.push((mark, found)),
        }
        found
    }
}

/// Inline text with `**bold**`, `*italic*` or `_italic_`, `` `code` ``, and `[text](https://...)`.
fn inline_nodes(text: &str) -> Vec<Value> {
    let mut nodes = Vec::new();
    let mut plain = String::new();
    let mut marks = Marks {
        text,
        seen: Vec::new(),
    };
    let mut index = 0;
    let flush = |plain: &mut String, nodes: &mut Vec<Value>| {
        if !plain.is_empty() {
            nodes.push(json!({ "type": "text", "text": std::mem::take(plain) }));
        }
    };
    while let Some(first) = text.get(index..).and_then(|rest| rest.chars().next()) {
        let rest = &text[index..];
        let marked = if rest.starts_with("**") {
            marks
                .next("**", index + 2)
                .map(|end| (index + 2, end, end + 2, "strong"))
        } else if first == '`' {
            marks
                .next("`", index + 1)
                .map(|end| (index + 1, end, end + 1, "code"))
        } else if first == '*' && starts_italics(text, index, '*') {
            marks
                .next(ENDS_STAR, index + 1)
                .map(|end| (index + 1, end, end + 1, "em"))
        } else if first == '_' && starts_italics(text, index, '_') {
            marks
                .next(ENDS_UNDERSCORE, index + 1)
                .map(|end| (index + 1, end, end + 1, "em"))
        } else {
            None
        };
        if let Some((start, end, next, mark)) = marked.filter(|(start, end, ..)| end > start) {
            flush(&mut plain, &mut nodes);
            nodes.push(
                json!({ "type": "text", "text": &text[start..end], "marks": [{ "type": mark }] }),
            );
            index = next;
            continue;
        }
        if first == '['
            && let Some(close) = marks.next("](", index)
            && let Some(end) = marks.next(")", close + 2)
        {
            let label = &text[index + 1..close];
            let href = &text[close + 2..end];
            if href.starts_with("https://") || href.starts_with("http://") {
                flush(&mut plain, &mut nodes);
                nodes.push(json!({ "type": "text", "text": label,
                    "marks": [{ "type": "link", "attrs": { "href": href } }] }));
                index = end + 1;
                continue;
            }
        }
        plain.push(first);
        index += first.len_utf8();
    }
    flush(&mut plain, &mut nodes);
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_named_in_markdown_and_kept_when_it_is_saved() {
        let image = json!({ "type": "mediaSingle", "attrs": { "layout": "center" }, "content": [
            { "type": "media", "attrs": { "id": "uuid-1", "type": "file", "collection": "c", "alt": "login.png" } }
        ] });
        let doc = json!({ "type": "doc", "version": 1, "content": [
            { "type": "paragraph", "content": [{ "type": "text", "text": "Before" }] },
            image.clone(),
            { "type": "paragraph", "content": [{ "type": "text", "text": "After" }] }
        ] });
        let (markdown, names) = to_markdown_with_media(&doc);
        assert_eq!(markdown, "Before\n\n![login.png](media-0)\n\nAfter");
        assert_eq!(names, vec!["login.png"]);
        // Without names, images stay a note, as in comments.
        assert!(to_markdown(&doc).contains("*(attachment)*"));
        let edited =
            from_markdown_keeping_original("Changed\n\n![login.png](media-0)\n\nAfter", &doc);
        let content = edited["content"].as_array().unwrap();
        assert_eq!(content[1], image, "the image comes back as it was");
        assert_eq!(content[0]["content"][0]["text"], "Changed");
        // A removed image stays removed, and a reference to no image stays text.
        let removed = from_markdown_keeping_original("Only text\n\n![x](media-9)", &doc);
        assert!(!removed.to_string().contains("uuid-1"));
        assert!(removed.to_string().contains("media-9"));
    }

    fn doc(content: Value) -> Value {
        json!({ "type": "doc", "version": 1, "content": content })
    }

    fn text(text: &str) -> Value {
        json!({ "type": "text", "text": text })
    }

    #[test]
    fn documents_become_markdown() {
        let document = doc(json!([
            { "type": "heading", "attrs": { "level": 2 }, "content": [text("Goal")] },
            { "type": "paragraph", "content": [
                text("Fix "),
                { "type": "text", "text": "login", "marks": [{ "type": "strong" }] },
                text(" for "),
                { "type": "mention", "attrs": { "text": "@Sam Lee" } },
                { "type": "hardBreak" },
                { "type": "text", "text": "docs", "marks": [{ "type": "link", "attrs": { "href": "https://x.io" } }] }
            ] },
            { "type": "bulletList", "content": [
                { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("one")] }] },
                { "type": "listItem", "content": [
                    { "type": "paragraph", "content": [text("two")] },
                    { "type": "bulletList", "content": [
                        { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("nested")] }] }
                    ] }
                ] }
            ] },
            { "type": "orderedList", "attrs": { "order": 3 }, "content": [
                { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("third")] }] }
            ] },
            { "type": "codeBlock", "attrs": { "language": "rust" }, "content": [text("fn main() {}")] },
            { "type": "panel", "content": [{ "type": "paragraph", "content": [text("Careful")] }] },
            { "type": "table", "content": [
                { "type": "tableRow", "content": [
                    { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [text("A")] }] },
                    { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [text("B|C")] }] }
                ] },
                { "type": "tableRow", "content": [
                    { "type": "tableCell", "content": [{ "type": "paragraph", "content": [text("1")] }] }
                ] }
            ] },
            { "type": "paragraph", "content": [
                { "type": "date", "attrs": { "timestamp": "1762992000000" } },
                text(" "),
                { "type": "status", "attrs": { "text": "BLOCKED" } }
            ] },
            { "type": "mediaSingle", "content": [{ "type": "media", "attrs": {} }] }
        ]));
        assert_eq!(
            to_markdown(&document),
            "## Goal\n\n\
             Fix **login** for `@Sam Lee`  \n[docs](https://x.io)\n\n\
             - one\n- two\n  - nested\n\n\
             3. third\n\n\
             ```rust\nfn main() {}\n```\n\n\
             > Careful\n>\n\n\
             | A | B\\|C |\n| --- | --- |\n| 1 |  |\n\n\
             2025-11-13 `BLOCKED`\n\n\
             *(attachment)*"
        );
    }

    #[test]
    fn empty_and_odd_documents_do_not_fail() {
        assert_eq!(to_markdown(&Value::Null), "");
        assert_eq!(to_markdown(&doc(json!([]))), "");
        assert_eq!(
            to_markdown(&doc(json!([{ "type": "somethingNew", "content": [
            { "type": "paragraph", "content": [text("still shown")] }
        ] }]))),
            "still shown"
        );
    }

    #[test]
    fn markdown_becomes_a_document() {
        let document = from_markdown(
            "# Title\n\nSome **bold** and *em* and `code` and [a link](https://x.io).\nNext line\n\n\
             - one\n- two\n\n1. first\n2. second\n\n> quoted\n\n```js\nlet a = 1;\n```\n\n---",
        );
        assert_eq!(
            document,
            doc(json!([
                { "type": "heading", "attrs": { "level": 1 }, "content": [text("Title")] },
                { "type": "paragraph", "content": [
                    text("Some "),
                    { "type": "text", "text": "bold", "marks": [{ "type": "strong" }] },
                    text(" and "),
                    { "type": "text", "text": "em", "marks": [{ "type": "em" }] },
                    text(" and "),
                    { "type": "text", "text": "code", "marks": [{ "type": "code" }] },
                    text(" and "),
                    { "type": "text", "text": "a link", "marks": [{ "type": "link", "attrs": { "href": "https://x.io" } }] },
                    text("."),
                    { "type": "hardBreak" },
                    text("Next line")
                ] },
                { "type": "bulletList", "content": [
                    { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("one")] }] },
                    { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("two")] }] }
                ] },
                { "type": "orderedList", "content": [
                    { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("first")] }] },
                    { "type": "listItem", "content": [{ "type": "paragraph", "content": [text("second")] }] }
                ] },
                { "type": "blockquote", "content": [{ "type": "paragraph", "content": [text("quoted")] }] },
                { "type": "codeBlock", "attrs": { "language": "js" }, "content": [text("let a = 1;")] },
                { "type": "rule" }
            ]))
        );
    }

    #[test]
    fn unfinished_marks_and_other_links_stay_plain() {
        assert_eq!(
            from_markdown("2 * 3 = 6"),
            doc(json!([{ "type": "paragraph", "content": [text("2 * 3 = 6")] }]))
        );
        assert_eq!(
            from_markdown("[x](javascript:alert)"),
            doc(json!([{ "type": "paragraph", "content": [text("[x](javascript:alert)")] }]))
        );
        assert_eq!(from_markdown("  \n "), doc(json!([])));
    }

    /// Only a word or words set apart are italic: names with underscores, sums and file patterns stay as typed
    /// (2026-12-23: `claim_administrator_clients` was sent to Jira with its middle word italic and no underscores).
    #[test]
    fn marks_inside_names_and_beside_spaces_stay_as_typed() {
        for typed in [
            "It never looks at gen.claim_administrator_client_statuses today.",
            "a_b and c_d",
            "__init__ and _private",
            "2 * 3 * 4 = 24",
            "every *.rs and *.js file",
            "caf\u{e9}_au_lait",
        ] {
            assert_eq!(inline_nodes(typed), vec![text(typed)], "{typed}");
        }
        let em =
            |words: &str| json!({ "type": "text", "text": words, "marks": [{ "type": "em" }] });
        assert_eq!(
            inline_nodes("(_snake_case here_), *so*."),
            vec![
                text("("),
                em("snake_case here"),
                text("), "),
                em("so"),
                text(".")
            ]
        );
    }

    /// A mention and a status label come back as they were when the text around them is edited (2026-12-23: saving a
    /// description left each as plain text). Code of the same words in the original stays code.
    #[test]
    fn mentions_and_status_labels_are_kept_when_the_markdown_is_saved() {
        let mention = json!({ "type": "mention", "attrs": { "id": "sam-1", "text": "@Sam Lee" } });
        let status = json!({ "type": "status", "attrs": { "text": "BLOCKED", "color": "red" } });
        let original = doc(json!([
            { "type": "bulletList", "content": [{ "type": "listItem", "content": [
                { "type": "paragraph", "content": [text("Ask "), mention.clone(), text(", now "), status.clone()] }
            ] }] }
        ]));
        let markdown = to_markdown(&original);
        assert_eq!(markdown, "- Ask `@Sam Lee`, now `BLOCKED`");
        assert_eq!(
            from_markdown_keeping_original(&markdown, &original),
            original
        );
        let edited = from_markdown_keeping_original("`@Sam Lee` and `other`", &original);
        assert_eq!(edited["content"][0]["content"][0], mention);
        assert_eq!(
            edited["content"][0]["content"][2]["marks"][0]["type"],
            "code"
        );
        let code = json!({ "type": "text", "text": "BLOCKED", "marks": [{ "type": "code" }] });
        let both =
            doc(json!([{ "type": "paragraph", "content": [code.clone(), text(" "), status] }]));
        assert_eq!(
            from_markdown_keeping_original("`BLOCKED`", &both)["content"][0]["content"][0],
            code
        );
    }

    #[test]
    fn picked_mentions_become_mention_nodes() {
        let mentions = vec![
            ("@Sam".to_string(), "sam-1".to_string()),
            ("@Sam Lee".to_string(), "sam-2".to_string()),
        ];
        let doc = from_markdown_with_mentions(
            "Thanks @Sam Lee, and `@Sam` stays code. @Samuel is not one.",
            &mentions,
        );
        assert_eq!(
            doc["content"][0]["content"],
            json!([
                { "type": "text", "text": "Thanks " },
                { "type": "mention", "attrs": { "id": "sam-2", "text": "@Sam Lee" } },
                { "type": "text", "text": ", and " },
                { "type": "text", "text": "@Sam", "marks": [{ "type": "code" }] },
                { "type": "text", "text": " stays code. @Samuel is not one." },
            ])
        );
        assert_eq!(from_markdown_with_mentions("Hi", &[]), from_markdown("Hi"));
    }

    #[test]
    fn a_quote_written_without_a_space_is_a_quote() {
        assert_eq!(
            from_markdown(">quoted\n>> more\nafter"),
            doc(json!([
                { "type": "blockquote", "content": [
                    { "type": "paragraph", "content": [text("quoted"), { "type": "hardBreak" }, text("more")] }
                ] },
                { "type": "paragraph", "content": [text("after")] }
            ]))
        );
    }

    #[test]
    fn quotes_nest_only_so_deep_and_the_rest_stays_text() {
        let deep = "> ".repeat(100_000) + "end";
        let document = from_markdown(&deep);
        let mut node = &document["content"][0];
        let mut depth = 0;
        while node["type"] == "blockquote" {
            depth += 1;
            node = &node["content"][0];
        }
        assert_eq!(depth, MOST_QUOTES);
        assert_eq!(node["type"], "paragraph");
        assert!(
            node["content"][0]["text"]
                .as_str()
                .unwrap()
                .ends_with("> end")
        );
    }

    #[test]
    fn a_long_line_of_marks_is_read_once() {
        // Unfinished marks and brackets, each of which once read the rest of the line again.
        let line = String::from("*a _b `c ") + &"[d e ".repeat(60_000);
        let document = from_markdown(&line);
        assert_eq!(
            document["content"][0]["content"],
            json!([text(line.trim())])
        );
        let marked = "**b** `c` *e* _f_ [g](https://x.io) [h](ftp://x) caf\u{e9} ";
        let nodes = inline_nodes(marked);
        assert_eq!(
            nodes,
            vec![
                json!({ "type": "text", "text": "b", "marks": [{ "type": "strong" }] }),
                text(" "),
                json!({ "type": "text", "text": "c", "marks": [{ "type": "code" }] }),
                text(" "),
                json!({ "type": "text", "text": "e", "marks": [{ "type": "em" }] }),
                text(" "),
                json!({ "type": "text", "text": "f", "marks": [{ "type": "em" }] }),
                text(" "),
                json!({ "type": "text", "text": "g", "marks": [{ "type": "link", "attrs": { "href": "https://x.io" } }] }),
                text(" [h](ftp://x) caf\u{e9} "),
            ]
        );
    }

    #[test]
    fn links_go_only_to_web_addresses() {
        let linked = |href: &str| {
            to_markdown(&doc(json!([{ "type": "paragraph", "content": [
                { "type": "text", "text": "here", "marks": [{ "type": "link", "attrs": { "href": href } }] }
            ] }])))
        };
        assert_eq!(linked("https://x.io/a"), "[here](https://x.io/a)");
        assert_eq!(linked("mailto:sam@x.io"), "[here](mailto:sam@x.io)");
        assert_eq!(linked("javascript:alert(1)"), "here");
        assert_eq!(linked("file:///etc/passwd"), "here");
        assert_eq!(linked("https://x.io/a) [b](javascript:c"), "here");
        let card = |url: &str| {
            to_markdown(&doc(json!([{ "type": "paragraph", "content": [
                { "type": "inlineCard", "attrs": { "url": url } }
            ] }])))
        };
        assert_eq!(card("https://x.io/a"), "<https://x.io/a>");
        assert_eq!(card("javascript:alert(1)"), "`javascript:alert(1)`");
    }

    #[test]
    fn two_images_alike_are_both_kept_when_the_markdown_is_saved() {
        let image = json!({ "type": "mediaSingle", "content": [
            { "type": "media", "attrs": { "id": "same", "type": "file", "alt": "logo.png" } }
        ] });
        let original = doc(json!([image.clone(), image.clone()]));
        let (markdown, _) = to_markdown_with_media(&original);
        assert_eq!(markdown, "![logo.png](media-0)\n\n![logo.png](media-1)");
        assert_eq!(
            from_markdown_keeping_original(&markdown, &original),
            original
        );
        // A block of several images comes back once, where its first image is named.
        let group = json!({ "type": "mediaGroup", "content": [
            { "type": "media", "attrs": { "id": "a" } }, { "type": "media", "attrs": { "id": "b" } }
        ] });
        let original = doc(json!([group.clone()]));
        let saved =
            from_markdown_keeping_original("![image](media-0)\n\n![image](media-1)", &original);
        assert_eq!(saved["content"][0], group);
        assert_eq!(saved["content"][1]["type"], "paragraph");
    }

    #[test]
    fn markdown_survives_a_round_trip() {
        let markdown = "## Steps\n\n- open the page\n- click **Save**\n\nSee `config.json`.";
        assert_eq!(to_markdown(&from_markdown(markdown)), markdown);
    }
}
