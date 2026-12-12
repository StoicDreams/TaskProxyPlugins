//! Just enough YAML to read a workflow's `on.workflow_dispatch.inputs`: block maps and lists by indentation, flow
//! lists and maps on one line, quoted and plain scalars, block scalars (`|` and `>`), and comments. Anything else in
//! the file is read loosely and ignored, since only that block matters.

#[derive(Clone, Debug, PartialEq)]
pub enum Yaml {
    Map(Vec<(String, Yaml)>),
    List(Vec<Yaml>),
    Text(String),
    Null,
}

impl Yaml {
    pub fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Yaml::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Yaml::Text(text) => Some(text),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct Line {
    indent: usize,
    /// Without its indent or comment.
    text: String,
    /// As written, for block scalars, where `#` is text.
    raw: String,
}

/// Cuts a comment: a `#` at the start or after a space, outside quotes.
fn strip_comment(text: &str) -> &str {
    let (mut single, mut double) = (false, false);
    let mut previous = ' ';
    for (at, c) in text.char_indices() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '#' if !single && !double && previous.is_whitespace() => return text[..at].trim_end(),
            _ => {}
        }
        previous = c;
    }
    text.trim_end()
}

fn lines(source: &str) -> Vec<Line> {
    source
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|raw| {
            let raw = raw.replace('\t', "  ");
            let indent = raw.len() - raw.trim_start().len();
            Line {
                indent,
                text: strip_comment(raw.trim_start()).to_string(),
                raw,
            }
        })
        .collect()
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// A quoted scalar's text, or a plain one's.
fn unquote(text: &str) -> String {
    let text = text.trim();
    if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') {
        let inner = &text[1..text.len() - 1];
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        out
    } else if text.len() >= 2 && text.starts_with('\'') && text.ends_with('\'') {
        text[1..text.len() - 1].replace("''", "'")
    } else {
        text.to_string()
    }
}

/// Splits flow items at commas outside quotes and brackets.
fn split_flow(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let (mut depth, mut single, mut double) = (0i32, false, false);
    let mut current = String::new();
    for c in inner.chars() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '[' | '{' if !single && !double => depth += 1,
            ']' | '}' if !single && !double => depth -= 1,
            ',' if depth == 0 && !single && !double => {
                parts.push(std::mem::take(&mut current));
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    if !current.trim().is_empty() {
        parts.push(current);
    }
    parts
        .into_iter()
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

/// How deep lists and maps are read inside one another, on a line or by indentation. A workflow's inputs are a few
/// levels down, and a file nested deeper than this is not one a person wrote, so what is deeper is left out rather
/// than followed until the stack runs out.
const MOST_DEPTH: usize = 64;

/// A value written on the key's own line.
fn inline(text: &str) -> Yaml {
    inline_at(text, 0)
}

/// A value written on one line, `depth` flow lists or maps down. One nested past [`MOST_DEPTH`] is kept as its text.
fn inline_at(text: &str, depth: usize) -> Yaml {
    let text = text.trim();
    if text.is_empty() || text == "~" || text == "null" {
        Yaml::Null
    } else if depth < MOST_DEPTH && text.starts_with('[') && text.ends_with(']') {
        Yaml::List(
            split_flow(&text[1..text.len() - 1])
                .iter()
                .map(|part| inline_at(part, depth + 1))
                .collect(),
        )
    } else if depth < MOST_DEPTH && text.starts_with('{') && text.ends_with('}') {
        Yaml::Map(
            split_flow(&text[1..text.len() - 1])
                .iter()
                .filter_map(|part| split_key(part))
                .map(|(key, value)| (key, inline_at(&value, depth + 1)))
                .collect(),
        )
    } else {
        Yaml::Text(unquote(text))
    }
}

/// `key: value` at a colon followed by a space or the end, outside quotes.
fn split_key(text: &str) -> Option<(String, String)> {
    let (mut single, mut double) = (false, false);
    let bytes = text.as_bytes();
    for (at, c) in text.char_indices() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            ':' if !single && !double && (at + 1 == bytes.len() || bytes[at + 1] == b' ') => {
                return Some((unquote(&text[..at]), text[at + 1..].trim().to_string()));
            }
            _ => {}
        }
    }
    None
}

struct Parser {
    lines: Vec<Line>,
    at: usize,
    /// How many blocks deep the block being read is.
    depth: usize,
}

impl Parser {
    /// The next line with something on it.
    fn peek(&mut self) -> Option<&Line> {
        while self.at < self.lines.len() && self.lines[self.at].text.is_empty() {
            self.at += 1;
        }
        self.lines.get(self.at)
    }

    fn block(&mut self, indent: usize) -> Yaml {
        match self.peek().map(|line| (line.indent, is_item(&line.text))) {
            Some((at, true)) if at >= indent => self.list(at),
            Some((at, false)) if at >= indent => self.map(at),
            _ => Yaml::Null,
        }
    }

    /// Reads a list or map one level deeper. One nested past [`MOST_DEPTH`] is too deep to be a workflow's inputs:
    /// its lines, those indented as far as it or further, are passed over, not read.
    fn nested(&mut self, indent: usize, read: fn(&mut Parser, usize) -> Yaml) -> Yaml {
        if self.depth >= MOST_DEPTH {
            while self.peek().is_some_and(|line| line.indent >= indent) {
                self.at += 1;
            }
            return Yaml::Null;
        }
        self.depth += 1;
        let value = read(self, indent);
        self.depth -= 1;
        value
    }

    fn list(&mut self, indent: usize) -> Yaml {
        self.nested(indent, Parser::list_items)
    }

    fn map(&mut self, indent: usize) -> Yaml {
        self.nested(indent, Parser::map_entries)
    }

    fn list_items(&mut self, indent: usize) -> Yaml {
        let mut items = Vec::new();
        while let Some(line) = self.peek() {
            if line.indent != indent || !is_item(&line.text) {
                break;
            }
            let content = line.text[1..].trim_start().to_string();
            let inner = indent + 1 + (line.text.len() - 1 - content.len());
            if content.is_empty() {
                self.at += 1;
                items.push(self.block(indent + 1));
            } else if split_key(&content).is_some() && !content.starts_with(['[', '{', '"', '\'']) {
                // `- key: value` starts a map whose keys line up after the dash.
                self.lines[self.at].indent = inner;
                self.lines[self.at].text = content;
                items.push(self.map(inner));
            } else {
                self.at += 1;
                items.push(inline(&content));
            }
        }
        Yaml::List(items)
    }

    fn map_entries(&mut self, indent: usize) -> Yaml {
        let mut entries = Vec::new();
        while let Some(line) = self.peek() {
            if line.indent != indent || is_item(&line.text) {
                break;
            }
            let Some((key, value)) = split_key(&line.text) else {
                self.at += 1;
                continue;
            };
            self.at += 1;
            let value = if value.starts_with('|') || value.starts_with('>') {
                self.scalar(indent, value.starts_with('>'))
            } else if value.is_empty() {
                match self.peek().map(|next| (next.indent, is_item(&next.text))) {
                    Some((child, _)) if child > indent => self.block(child),
                    // A list may sit at its key's indent.
                    Some((child, true)) if child == indent => self.list(indent),
                    _ => Yaml::Null,
                }
            } else {
                inline(&value)
            };
            entries.push((key, value));
        }
        Yaml::Map(entries)
    }

    /// A block scalar's lines after its key, those indented more than it, joined.
    fn scalar(&mut self, indent: usize, folded: bool) -> Yaml {
        let mut taken: Vec<&Line> = Vec::new();
        while self.at < self.lines.len() {
            let line = &self.lines[self.at];
            if !line.raw.trim().is_empty() && line.indent <= indent {
                break;
            }
            taken.push(line);
            self.at += 1;
        }
        while taken.last().is_some_and(|line| line.raw.trim().is_empty()) {
            taken.pop();
        }
        let margin = taken
            .iter()
            .filter(|line| !line.raw.trim().is_empty())
            .map(|line| line.indent)
            .min()
            .unwrap_or(0);
        let texts: Vec<String> = taken
            .iter()
            .map(|line| line.raw.get(margin..).unwrap_or("").to_string())
            .collect();
        let text = if folded {
            let mut out = String::new();
            for text in texts {
                if text.is_empty() {
                    out.push('\n');
                } else {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push(' ');
                    }
                    out.push_str(&text);
                }
            }
            out
        } else {
            texts.join("\n")
        };
        Yaml::Text(text)
    }
}

pub fn parse(source: &str) -> Yaml {
    let mut parser = Parser {
        lines: lines(source),
        at: 0,
        depth: 0,
    };
    let first = parser.peek().map(|line| line.indent).unwrap_or(0);
    parser.block(first)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    String,
    Choice,
    Boolean,
    Number,
    Environment,
}

/// One of a workflow's inputs when started by hand.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: String,
    pub kind: Kind,
    pub options: Vec<String>,
}

fn scalar_text(value: Option<&Yaml>) -> String {
    match value {
        Some(Yaml::Text(text)) => text.clone(),
        _ => String::new(),
    }
}

/// The inputs a workflow takes when started by hand, or `None` when it can't be: its file has no
/// `workflow_dispatch` trigger.
pub fn dispatch_inputs(source: &str) -> Option<Vec<Input>> {
    let workflow = parse(source);
    // YAML 1.1 reads a bare `on` as true, so some files quote it, and tools that rewrote them may say `true`.
    let on = workflow.get("on").or_else(|| workflow.get("true"))?;
    let dispatch = match on {
        Yaml::Text(text) => return (text == "workflow_dispatch").then(Vec::new),
        Yaml::List(items) => {
            return items
                .iter()
                .any(|item| item.text() == Some("workflow_dispatch"))
                .then(Vec::new);
        }
        Yaml::Map(_) => on.get("workflow_dispatch")?,
        Yaml::Null => return None,
    };
    let Some(Yaml::Map(inputs)) = dispatch.get("inputs") else {
        return Some(Vec::new());
    };
    Some(
        inputs
            .iter()
            .map(|(name, input)| {
                let kind = match scalar_text(input.get("type")).as_str() {
                    "choice" => Kind::Choice,
                    "boolean" => Kind::Boolean,
                    "number" => Kind::Number,
                    "environment" => Kind::Environment,
                    _ => Kind::String,
                };
                Input {
                    name: name.clone(),
                    description: scalar_text(input.get("description")).trim().to_string(),
                    required: scalar_text(input.get("required")) == "true",
                    default: scalar_text(input.get("default")),
                    kind,
                    options: match input.get("options") {
                        Some(Yaml::List(items)) => items
                            .iter()
                            .filter_map(|item| item.text().map(String::from))
                            .collect(),
                        _ => Vec::new(),
                    },
                }
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELEASE: &str = r#"# Builds and publishes a release.
name: Release
run-name: Release ${{ inputs.version }} # shown in the list

on:
  push:
    tags: ["v*"]
  workflow_dispatch:
    inputs:
      version:
        description: 'The version to release, such as 2.4.0'
        required: true
        type: string
      channel:
        description: "Where it goes: stable or beta"
        type: choice
        default: beta
        options:
          - stable
          - beta
          - "nightly # not a comment"
      dry-run:
        description: >
          Build everything
          but publish nothing.
        type: boolean
        default: false
      target:
        type: environment
        required: false
      retries:
        type: number
        default: 3
      notes:
        description: |
          Markdown for the notes.
          # Kept as text.

jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - name: Build
        run: |
          cargo build --release
"#;

    #[test]
    fn a_release_workflows_inputs_are_read_with_their_details() {
        let inputs = dispatch_inputs(RELEASE).unwrap();
        let names: Vec<&str> = inputs.iter().map(|input| input.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "version", "channel", "dry-run", "target", "retries", "notes"
            ]
        );
        assert_eq!(
            inputs[0],
            Input {
                name: "version".into(),
                description: "The version to release, such as 2.4.0".into(),
                required: true,
                default: String::new(),
                kind: Kind::String,
                options: Vec::new(),
            }
        );
        assert_eq!(inputs[1].kind, Kind::Choice);
        assert_eq!(inputs[1].description, "Where it goes: stable or beta");
        assert_eq!(inputs[1].default, "beta");
        assert_eq!(
            inputs[1].options,
            vec!["stable", "beta", "nightly # not a comment"]
        );
        assert_eq!(inputs[2].kind, Kind::Boolean);
        assert_eq!(
            inputs[2].description,
            "Build everything but publish nothing."
        );
        assert_eq!(inputs[2].default, "false");
        assert_eq!(inputs[3].kind, Kind::Environment);
        assert!(!inputs[3].required);
        assert_eq!(
            (inputs[4].kind.clone(), inputs[4].default.as_str()),
            (Kind::Number, "3")
        );
        assert_eq!(
            inputs[5].description,
            "Markdown for the notes.\n# Kept as text."
        );
    }

    #[test]
    fn triggers_without_inputs_or_without_workflow_dispatch() {
        assert_eq!(
            dispatch_inputs("on: workflow_dispatch\njobs: {}\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("on: [push, workflow_dispatch]\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("on:\n  - push\n  - workflow_dispatch\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("on:\n  push:\n    branches: [main]\n  workflow_dispatch:\n"),
            Some(Vec::new())
        );
        assert_eq!(
            dispatch_inputs("\"on\":\n  workflow_dispatch: {}\n"),
            Some(Vec::new())
        );
        assert_eq!(dispatch_inputs("on:\n  push:\n  pull_request:\n"), None);
        assert_eq!(dispatch_inputs("on: push\n"), None);
        assert_eq!(dispatch_inputs("name: no triggers\n"), None);
        assert_eq!(dispatch_inputs(""), None);
    }

    /// How deep a value's lists and maps go inside one another.
    fn depth_of(value: &Yaml) -> usize {
        match value {
            Yaml::Map(entries) => 1 + entries.iter().map(|(_, v)| depth_of(v)).max().unwrap_or(0),
            Yaml::List(items) => 1 + items.iter().map(depth_of).max().unwrap_or(0),
            _ => 0,
        }
    }

    /// A file nested without end, on one line or by indentation, is read to a fixed depth and no further, and the
    /// inputs written before it are still found.
    #[test]
    fn nesting_without_end_is_read_to_a_fixed_depth() {
        let deep = 20_000;
        let flow = format!(
            "on:\n  workflow_dispatch:\n    inputs:\n      level:\n        options: {}x{}\n",
            "[".repeat(deep),
            "]".repeat(deep)
        );
        assert!(depth_of(&parse(&flow)) <= MOST_DEPTH * 2);
        assert_eq!(dispatch_inputs(&flow).unwrap()[0].name, "level");
        let flow_maps = format!("a: {}b: 1{}\n", "{b: ".repeat(deep), "}".repeat(deep));
        assert!(depth_of(&parse(&flow_maps)) <= MOST_DEPTH * 2);

        let mut blocks = String::from("on: workflow_dispatch\njobs:\n");
        for level in 1..=600 {
            blocks.push_str(&format!("{}k:\n", " ".repeat(level)));
        }
        blocks.push_str("after: here\n");
        let read = parse(&blocks);
        assert!(depth_of(&read) <= MOST_DEPTH);
        assert_eq!(read.get("after"), Some(&Yaml::Text("here".into())));
        assert_eq!(dispatch_inputs(&blocks), Some(Vec::new()));

        // A list at its key's indent whose items start maps goes a level deeper with each line, without a block.
        let mut items = String::from("a:\n");
        for level in 0..600 {
            items.push_str(&format!("{}- k:\n", "  ".repeat(level)));
        }
        assert!(depth_of(&parse(&items)) <= MOST_DEPTH);
    }

    #[test]
    fn tabs_flow_maps_and_lists_at_their_keys_indent_are_read() {
        let source = "on:\n  workflow_dispatch:\n    inputs:\n      level:\n        type: choice\n        options:\n        - low\n        - high\n      flags: { description: 'Extra flags', required: true }\n";
        let inputs = dispatch_inputs(source).unwrap();
        assert_eq!(inputs[0].options, vec!["low", "high"]);
        assert_eq!(inputs[1].description, "Extra flags");
        assert!(inputs[1].required);
        assert_eq!(
            parse("a:\n\tb: c\n").get("a").and_then(|a| a.get("b")),
            Some(&Yaml::Text("c".into()))
        );
    }
}
