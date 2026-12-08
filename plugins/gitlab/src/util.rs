//! Small helpers every page shares: params and form values, links to pages and to GitLab, dates and code blocks.
use crate::client::on_server;
use taskproxy_plugin_sdk::ui::{self, Action, Node};
use taskproxy_plugin_sdk::{ActionRequest, HostAction, Map, Value};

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
    param(&request.form, name)
}

/// A form's text value as written, keeping its spacing, for markdown.
pub fn form_raw(request: &ActionRequest, name: &str) -> String {
    request
        .form
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// A multiselect's values, from a list or text separated by commas.
pub fn form_list(values: &Map<String, Value>, name: &str) -> Vec<String> {
    match values.get(name) {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect(),
        Some(Value::String(text)) => text
            .split(',')
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

/// The text at a JSON pointer, or `""`; numbers as their digits.
pub fn text(value: &Value, pointer: &str) -> String {
    match value.pointer(pointer) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// The list at a JSON pointer, or none.
pub fn list<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// The day of a GitLab time, as `2026-11-30`.
pub fn day(iso: &str) -> String {
    iso.chars().take(10).collect()
}

/// Text in a fenced code block, with a fence longer than any run of backticks in it, so it can't end early.
pub fn fence(text: &str, language: &str) -> String {
    let (mut longest, mut run) = (0, 0);
    for c in text.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat((longest + 1).max(3));
    format!(
        "{fence}{language}\n{}\n{fence}",
        text.trim_end_matches('\n')
    )
}

/// An action that opens one of the plugin's pages in place.
pub fn go_to(label: impl Into<String>, page: &str, pairs: &[(&str, &str)]) -> Action {
    let mut action = Action::new("go", label).param("to", page);
    for (key, value) in pairs.iter().filter(|(_, value)| !value.is_empty()) {
        action = action.param(key, *value);
    }
    action
}

/// An action that opens one of the plugin's pages beside the current one, as an issue beside its list.
pub fn side(label: impl Into<String>, page: &str, pairs: &[(&str, &str)]) -> Action {
    let mut action = go_to(label, page, pairs);
    action.id = String::from("side");
    action
}

/// A link that opens a GitLab address in the browser; plain text for an address that isn't GitLab's.
pub fn open(url: &str, label: &str) -> Node {
    if !on_server(url) {
        return ui::text(label);
    }
    ui::link(
        label.to_string(),
        Action::host(
            label.to_string(),
            HostAction::OpenUrl {
                url: url.to_string(),
            },
        ),
    )
}

/// A button that opens a GitLab address in the browser.
pub fn open_button(url: &str) -> Option<Node> {
    on_server(url).then(|| {
        ui::button(
            Action::host(
                "Open on GitLab",
                HostAction::OpenUrl {
                    url: url.to_string(),
                },
            )
            .icon("arrow-corner-from-square"),
            "",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use taskproxy_plugin_sdk::json;

    #[test]
    fn fences_outlast_the_backticks_inside() {
        assert_eq!(fence("a ``` b\n", "diff"), "````diff\na ``` b\n````");
        assert_eq!(fence("plain", ""), "```\nplain\n```");
    }

    #[test]
    fn values_are_read_from_lists_text_and_numbers() {
        let values = json!({ "labels": ["bug", " ", "ui"], "csv": "a, b,,c", "n": 12 });
        let values = values.as_object().unwrap();
        assert_eq!(form_list(values, "labels"), ["bug", "ui"]);
        assert_eq!(form_list(values, "csv"), ["a", "b", "c"]);
        assert_eq!(param(values, "n"), "12");
        assert_eq!(day("2026-11-30T10:00:00.000Z"), "2026-11-30");
        assert!(
            matches!(open("https://example.com/x", "x"), Node::Text { .. }),
            "only GitLab's addresses open"
        );
    }
}
