//! Merge requests: the open ones, those waiting on your review first and approved in place; one beside the list with
//! its changes file by file, discussion threads beside their lines, comments and replies; merging once its pipeline
//! passed (or set to merge when it does); and its title and description drafted by AI from its commits and diff.
use crate::client::{GitLab, Project};
use crate::images;
use crate::issues::notes;
use crate::util::{day, fence, form, form_raw, list, open, open_button, param, side, text};
use crate::{MOST, as_text, status_theme};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Column, Field, FieldKind, Node, TableRow};
use taskproxy_plugin_sdk::*;

/// Whether a merge request waits on `me`'s review: one of its reviewers, it isn't theirs, and it isn't a draft.
pub fn waits_on(mr: &Value, me: u64) -> bool {
    mr["draft"] != true
        && mr["author"]["id"].as_u64() != Some(me)
        && mr["reviewers"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|r| r["id"].as_u64() == Some(me))
}

fn approve_button(iid: u64) -> Node {
    ui::button(
        Action::new("mr.approve", format!("Approve !{iid}"))
            .param("iid", iid)
            .confirm(format!("Approve !{iid}?")),
        "success",
    )
}

/// The open merge requests, each opened beside the list.
pub fn list_page(gl: &GitLab, project: &Project) -> Result<Node> {
    let me = gl.me().unwrap_or(0);
    let found = gl.get(project.api(&format!(
        "merge_requests?state=opened&order_by=updated_at&per_page={MOST}"
    )))?;
    let mut mrs: Vec<&Value> = found.as_array().into_iter().flatten().take(MOST).collect();
    // (Those waiting on your review first)
    mrs.sort_by_key(|mr| !waits_on(mr, me));
    let rows: Vec<TableRow> = mrs
        .into_iter()
        .map(|mr| {
            let iid = mr["iid"].as_u64().unwrap_or(0);
            let waiting = waits_on(mr, me);
            let approve = if waiting {
                approve_button(iid)
            } else {
                ui::muted(if mr["draft"] == true { "Draft" } else { "" })
            };
            TableRow {
                cells: vec![
                    open(
                        mr["web_url"].as_str().unwrap_or_default(),
                        &format!("!{iid}"),
                    ),
                    ui::text(mr["title"].as_str().unwrap_or_default()),
                    ui::muted(mr["source_branch"].as_str().unwrap_or_default()),
                    ui::muted(mr["author"]["name"].as_str().unwrap_or_default()),
                    approve,
                ],
                action: Some(side(
                    format!("Open !{iid}"),
                    "merge-request",
                    &[("iid", &iid.to_string())],
                )),
                theme: if waiting {
                    String::from("info")
                } else {
                    String::new()
                },
            }
        })
        .collect();
    if rows.is_empty() {
        return Ok(ui::empty("No merge requests are open in this project."));
    }
    Ok(Node::Table {
        columns: ["Merge request", "Title", "Branch", "By", "Your review"]
            .into_iter()
            .map(Column::from)
            .collect(),
        rows,
        angled: false,
    })
}

/// A discussion thread, on a line of a file's diff or on the merge request as a whole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub id: String,
    /// The file it's on, or `""` for one on the whole merge request.
    pub path: String,
    pub line: Option<u64>,
    /// `new` for a line as changed, `old` for a removed line.
    pub side: String,
    pub resolvable: bool,
    pub resolved: bool,
    /// Each note's author, day and markdown.
    pub notes: Vec<(String, String, String)>,
}

/// The threads of a merge request's discussions, leaving out GitLab's own notes of what changed.
pub fn threads(found: &Value) -> Vec<Thread> {
    list(found, "")
        .iter()
        .filter_map(|discussion| {
            let notes: Vec<&Value> = list(discussion, "/notes")
                .iter()
                .filter(|n| n["system"] != true)
                .collect();
            let first = *notes.first()?;
            let position = &first["position"];
            let (line, side, path) =
                match (position["new_line"].as_u64(), position["old_line"].as_u64()) {
                    (Some(line), _) => (Some(line), "new", text(position, "/new_path")),
                    (None, Some(line)) => (Some(line), "old", text(position, "/old_path")),
                    _ => (None, "new", text(position, "/new_path")),
                };
            Some(Thread {
                id: text(discussion, "/id"),
                path,
                line,
                side: side.to_string(),
                resolvable: first["resolvable"] == true,
                resolved: notes.iter().all(|n| n["resolved"] == true)
                    && first["resolvable"] == true,
                notes: notes
                    .iter()
                    .map(|n| {
                        (
                            text(n, "/author/name"),
                            day(&text(n, "/created_at")),
                            text(n, "/body"),
                        )
                    })
                    .collect(),
            })
        })
        .collect()
}

/// Which line of each side a diff line is: `(old, new)`, `None` on the side it isn't on. Headers are neither.
fn walk(diff: &str) -> Vec<(String, Option<u64>, Option<u64>)> {
    let (mut old, mut new) = (0u64, 0u64);
    diff.lines()
        .map(|line| {
            let at = if let Some(header) = line.strip_prefix("@@") {
                // @@ -12,7 +12,9 @@: the next lines start at 12 on both sides.
                let mut numbers = header.split_whitespace();
                let start = |part: Option<&str>, sign: char| {
                    part.and_then(|p| p.strip_prefix(sign))
                        .and_then(|p| p.split(',').next())
                        .and_then(|p| p.parse::<u64>().ok())
                        .unwrap_or(1)
                };
                old = start(numbers.next(), '-').saturating_sub(1);
                new = start(numbers.next(), '+').saturating_sub(1);
                (None, None)
            } else if line.starts_with('+') {
                new += 1;
                (None, Some(new))
            } else if line.starts_with('-') {
                old += 1;
                (Some(old), None)
            } else if line.starts_with('\\') {
                (None, None)
            } else {
                old += 1;
                new += 1;
                (Some(old), Some(new))
            };
            (line.to_string(), at.0, at.1)
        })
        .collect()
}

/// The old and new line numbers of a line of the diff, by its number on one side, as GitLab needs both for a line
/// that didn't change. `None` when the diff doesn't show that line.
pub fn line_pair(diff: &str, side: &str, line: u64) -> Option<(Option<u64>, Option<u64>)> {
    walk(diff)
        .into_iter()
        .find(|(_, old, new)| {
            if side == "old" {
                *old == Some(line)
            } else {
                *new == Some(line)
            }
        })
        .map(|(_, old, new)| (old, new))
}

/// A part of a file's diff: code, or the threads on the line just before.
#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Code(String),
    Threads(Vec<usize>),
}

/// Splits a file's diff after each line a thread is on, so the threads show beside their lines. Returns the parts and
/// the threads whose lines aren't in the diff, such as outdated ones.
pub fn interleave(diff: &str, threads: &[&Thread]) -> (Vec<Part>, Vec<usize>) {
    let mut parts = Vec::new();
    let mut placed = vec![false; threads.len()];
    let mut code = String::new();
    for (line, old, new) in walk(diff) {
        code.push_str(&line);
        code.push('\n');
        let here: Vec<usize> = threads
            .iter()
            .enumerate()
            .filter(|(index, thread)| {
                !placed[*index]
                    && thread.line.is_some()
                    && thread.line == if thread.side == "old" { old } else { new }
            })
            .map(|(index, _)| index)
            .collect();
        if !here.is_empty() {
            for index in &here {
                placed[*index] = true;
            }
            parts.push(Part::Code(std::mem::take(&mut code)));
            parts.push(Part::Threads(here));
        }
    }
    if !code.is_empty() {
        parts.push(Part::Code(code));
    }
    (
        parts,
        (0..threads.len()).filter(|index| !placed[*index]).collect(),
    )
}

/// One thread: its notes, a reply box, and Resolve or Unresolve.
fn thread_node(gl: &GitLab, project: &Project, thread: &Thread, iid: u64) -> Node {
    let mut children = Vec::new();
    for (who, when, body) in &thread.notes {
        children.push(ui::row(vec![
            ui::strong(who.clone()),
            ui::muted(when.clone()),
        ]));
        children.push(images::markdown(gl, project, body));
    }
    let mut buttons = Vec::new();
    if thread.resolvable {
        let (label, icon) = if thread.resolved {
            ("Unresolve", "undo")
        } else {
            ("Resolve", "check")
        };
        buttons.push(ui::button(
            Action::new("mr.resolve", label)
                .icon(icon)
                .param("iid", iid)
                .param("discussion", thread.id.clone())
                .param("resolved", !thread.resolved),
            "secondary",
        ));
    }
    children.push(Node::Form {
        fields: vec![Field::new(FieldKind::Textarea, "body", "Reply").placeholder("Markdown")],
        submit: Action::new("mr.reply", "Reply")
            .icon("reply")
            .param("iid", iid)
            .param("discussion", thread.id.clone()),
        cancel: None,
        buttons,
        children: Vec::new(),
        inline: false,
        changed: None,
    });
    let place = match (thread.line, thread.side.as_str()) {
        (Some(line), "old") => format!("Removed line {line}"),
        (Some(line), _) => format!("Line {line}"),
        _ if thread.path.is_empty() => String::from("Discussion"),
        _ => String::from("On the file"),
    };
    let count = thread.notes.len();
    let mut subtitle = format!(
        "{count} {}",
        if count == 1 { "comment" } else { "comments" }
    );
    if thread.resolved {
        subtitle.push_str(", resolved");
    }
    Node::Section {
        key: format!("thread:{}", thread.id),
        title: format!(
            "{place} · {}",
            thread.notes.first().map(|n| n.0.as_str()).unwrap_or("")
        ),
        subtitle: Some(subtitle),
        open: !thread.resolved,
        children,
    }
}

/// Each changed file: its diff with the threads beside their lines, and a box to comment on one of its lines.
fn files_section(
    gl: &GitLab,
    project: &Project,
    mr: &Value,
    iid: u64,
    threads: &[Thread],
) -> Result<Vec<Node>> {
    let diffs = gl.get(project.api(&format!("merge_requests/{iid}/diffs?per_page=100")))?;
    let files = list(&diffs, "");
    let mut children = vec![ui::heading(format!("Changes ({})", files.len()), 3)];
    if files.is_empty() {
        children.push(ui::empty("No files changed."));
    }
    for file in files {
        let path = text(file, "/new_path");
        let old_path = text(file, "/old_path");
        let on_file: Vec<&Thread> = threads
            .iter()
            .filter(|t| !t.path.is_empty() && (t.path == path || t.path == old_path))
            .collect();
        let open_threads = on_file.iter().filter(|t| !t.resolved).count();
        let kind = if file["new_file"] == true {
            "added"
        } else if file["deleted_file"] == true {
            "deleted"
        } else if file["renamed_file"] == true {
            "renamed"
        } else {
            "changed"
        };
        let mut subtitle = String::from(kind);
        if !on_file.is_empty() {
            subtitle.push_str(&format!(
                ", {open_threads} {} open",
                if open_threads == 1 {
                    "thread"
                } else {
                    "threads"
                }
            ));
        }
        let diff = text(file, "/diff");
        let mut inside = Vec::new();
        let unplaced = if diff.trim().is_empty() {
            inside.push(ui::muted("This diff is too large or binary to show here. Open the merge request on GitLab to see it."));
            (0..on_file.len()).collect()
        } else {
            let (parts, unplaced) = interleave(&diff, &on_file);
            for part in parts {
                match part {
                    Part::Code(code) => inside.push(ui::markdown(fence(&code, "diff"))),
                    Part::Threads(indexes) => inside.extend(
                        indexes
                            .iter()
                            .map(|i| thread_node(gl, project, on_file[*i], iid)),
                    ),
                }
            }
            unplaced
        };
        inside.extend(
            unplaced
                .into_iter()
                .map(|i| thread_node(gl, project, on_file[i], iid)),
        );
        if !diff.trim().is_empty() && mr["state"] == "opened" {
            inside.push(Node::Form {
                fields: vec![
                    Field::new(FieldKind::Number, "line", "Line").required(),
                    Field::new(FieldKind::Select, "side", "Of")
                        .options(vec![
                            Choice::new("new", "The changed file"),
                            Choice::new("old", "The file before"),
                        ])
                        .value("new"),
                    Field::new(FieldKind::Textarea, "body", "Comment on a line")
                        .placeholder("Markdown"),
                ],
                submit: Action::new("mr.line", "Comment")
                    .icon("send")
                    .param("iid", iid)
                    .param("path", path.clone()),
                cancel: None,
                buttons: Vec::new(),
                children: Vec::new(),
                inline: false,
                changed: None,
            });
        }
        children.push(Node::Section {
            key: format!("file:{path}"),
            title: path,
            subtitle: Some(subtitle),
            open: open_threads > 0,
            children: inside,
        });
    }
    Ok(children)
}

/// The merge request's pipeline status, from its own answer.
fn pipeline_status(mr: &Value) -> String {
    text(mr, "/head_pipeline/status")
}

/// A pipeline still on its way, which the merge request can be set to merge after.
fn running(status: &str) -> bool {
    matches!(
        status,
        "created" | "waiting_for_resource" | "preparing" | "pending" | "running" | "scheduled"
    )
}

/// Merging, when it can: now once the pipeline passed, or set to merge when it does.
fn merge_part(mr: &Value, iid: u64) -> Node {
    let target = text(mr, "/target_branch");
    match text(mr, "/state").as_str() {
        "merged" => return ui::notice(format!("Merged into {target}."), "success"),
        "closed" => return ui::notice("This merge request is closed.", "info"),
        _ => {}
    }
    if mr["draft"] == true {
        return ui::notice(
            "This is a draft. Mark it ready on GitLab before merging.",
            "info",
        );
    }
    if mr["has_conflicts"] == true {
        return ui::notice(
            format!(
                "This branch has conflicts with {target}. Resolve them, then push, before merging."
            ),
            "warning",
        );
    }
    if mr["merge_when_pipeline_succeeds"] == true {
        return ui::toolbar(vec![
            ui::notice("It merges once its pipeline passes.", "info"),
            ui::button(
                Action::new("mr.cancel_merge", "Don't merge when it passes").param("iid", iid),
                "secondary",
            ),
        ]);
    }
    let status = pipeline_status(mr);
    let sha = text(mr, "/sha");
    let merge = |label: String| {
        ui::button(
            Action::new("mr.merge", label.clone())
                .icon("code-merge")
                .param("iid", iid)
                .param("sha", sha.clone())
                .confirm(format!("{label}: !{iid} into {target}?")),
            "primary",
        )
    };
    let mut row = Vec::new();
    match status.as_str() {
        "failed" | "canceled" => {
            let pipeline = text(mr, "/head_pipeline/id");
            row.push(ui::notice(
                format!("Its pipeline {status}. Fix it or retry its jobs before merging."),
                "warning",
            ));
            if !pipeline.is_empty() {
                row.push(ui::link(
                    format!("Open pipeline #{pipeline}"),
                    side(
                        format!("Open pipeline #{pipeline}"),
                        "pipeline",
                        &[("id", &pipeline)],
                    ),
                ));
            }
        }
        status if running(status) => {
            row.push(merge(String::from("Merge when the pipeline passes")))
        }
        _ => row.push(merge(String::from("Merge"))),
    }
    if text(mr, "/detailed_merge_status") == "not_approved" {
        row.push(ui::muted(
            "Approvals are missing, so GitLab may refuse to merge.",
        ));
    }
    ui::toolbar(row)
}

fn state_badge(mr: &Value) -> Node {
    match (text(mr, "/state").as_str(), mr["draft"] == true) {
        ("merged", _) => ui::badge("Merged", "primary"),
        ("closed", _) => ui::badge("Closed", "secondary"),
        (_, true) => ui::badge("Draft", "secondary"),
        _ => ui::badge("Open", "success"),
    }
}

fn iid_param(params: &Map<String, Value>) -> Result<u64> {
    param(params, "iid")
        .trim_start_matches('!')
        .parse()
        .map_err(|_| Error::new("Which merge request?"))
}

/// Where an AI draft of a merge request's title and description is kept until it's saved or cleared.
fn draft_key(project: &Project, iid: u64) -> String {
    format!("mr-draft:{}!{iid}", project.path)
}

/// One merge request.
pub fn page(gl: &GitLab, project: &Project, params: &Map<String, Value>) -> Result<Node> {
    let iid = iid_param(params)?;
    let mr = gl.get(project.api(&format!("merge_requests/{iid}")))?;
    let discussions =
        gl.get(project.api(&format!("merge_requests/{iid}/discussions?per_page=100")))?;
    let commits = gl.get(project.api(&format!("merge_requests/{iid}/commits?per_page=100")))?;
    let threads = threads(&discussions);
    let draft = gl
        .host
        .store_get(&draft_key(project, iid))?
        .unwrap_or(Value::Null);
    let opened = text(&mr, "/state") == "opened";
    let mut toolbar: Vec<Node> = open_button(&text(&mr, "/web_url")).into_iter().collect();
    toolbar.push(ui::button(
        Action::new("mr.refresh", "Refresh").icon("refresh"),
        "",
    ));
    if opened {
        toolbar.push(ui::toggle("Edit", "mr-edit"));
        toolbar.push(ui::button(
            Action::new("mr.ai", "Draft with AI")
                .icon("sparkles")
                .param("iid", iid),
            "secondary",
        ));
        if waits_on(&mr, gl.me().unwrap_or(0)) {
            toolbar.push(approve_button(iid));
        }
    }
    let title = Some(text(&draft, "/title"))
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| text(&mr, "/title"));
    let description = if draft.is_null() {
        text(&mr, "/description")
    } else {
        text(&draft, "/body")
    };
    let mut edit = Vec::new();
    if !draft.is_null() {
        edit.push(ui::notice("The title and description are a draft written with AI. Read them and change what they got wrong before saving.", "info"));
    }
    edit.push(Node::Form {
        fields: vec![
            Field::new(FieldKind::Text, "title", "Title")
                .value(title)
                .required(),
            Field::new(FieldKind::Textarea, "description", "Description").value(description),
        ],
        submit: Action::new("mr.edit", "Save")
            .icon("save")
            .param("iid", iid),
        cancel: None,
        buttons: if draft.is_null() {
            Vec::new()
        } else {
            vec![ui::button(
                Action::new("mr.discard", "Clear the draft")
                    .icon("trash")
                    .param("iid", iid),
                "secondary",
            )]
        },
        children: Vec::new(),
        inline: false,
        changed: None,
    });
    let status = pipeline_status(&mr);
    let mut children = vec![
        ui::row(vec![
            state_badge(&mr),
            ui::heading(format!("!{iid} {}", text(&mr, "/title")), 2),
        ]),
        ui::muted(format!(
            "{} wants to merge {} into {}, opened {}.",
            text(&mr, "/author/name"),
            text(&mr, "/source_branch"),
            text(&mr, "/target_branch"),
            day(&text(&mr, "/created_at"))
        )),
        ui::toolbar(toolbar),
        ui::panel("mr-edit", !draft.is_null(), edit),
        merge_part(&mr, iid),
    ];
    if !status.is_empty() {
        let pipeline = text(&mr, "/head_pipeline/id");
        children.push(ui::row(vec![
            ui::badge(format!("Pipeline {status}"), status_theme(&status)),
            ui::link(
                format!("Pipeline #{pipeline}"),
                side(
                    format!("Open pipeline #{pipeline}"),
                    "pipeline",
                    &[("id", &pipeline)],
                ),
            ),
        ]));
    }
    let body = text(&mr, "/description");
    children.push(Node::Section {
        key: String::from("mr-description"),
        title: String::from("Description"),
        subtitle: None,
        open: true,
        children: vec![if body.trim().is_empty() {
            ui::muted("No description.")
        } else {
            images::markdown(gl, project, &body)
        }],
    });
    let commit_rows: Vec<TableRow> = list(&commits, "")
        .iter()
        .map(|c| TableRow {
            cells: vec![
                open(&text(c, "/web_url"), &text(c, "/short_id")),
                ui::text(text(c, "/title")),
                ui::muted(text(c, "/author_name")),
            ],
            action: None,
            theme: String::new(),
        })
        .collect();
    children.push(Node::Section {
        key: String::from("mr-commits"),
        title: format!("Commits ({})", commit_rows.len()),
        subtitle: None,
        open: false,
        children: vec![Node::Table {
            columns: ["Commit", "Title", "By"]
                .into_iter()
                .map(Column::from)
                .collect(),
            rows: commit_rows,
            angled: false,
        }],
    });
    children.extend(files_section(gl, project, &mr, iid, &threads)?);
    children.push(ui::heading("Discussion", 3));
    let general: Vec<&Thread> = threads.iter().filter(|t| t.path.is_empty()).collect();
    if general.is_empty() {
        children.push(ui::empty("No comments yet. Write the first one below."));
    }
    for thread in general {
        // (A single comment, as GitLab shows one not started as a thread)
        if !thread.resolvable && thread.notes.len() == 1 {
            children.extend(notes(gl, project, &json!([{ "author": { "name": thread.notes[0].0 }, "created_at": thread.notes[0].1, "body": thread.notes[0].2 }])));
        } else {
            children.push(thread_node(gl, project, thread, iid));
        }
    }
    children.push(ui::form(
        vec![Field::new(FieldKind::Textarea, "body", "Add a comment").placeholder("Markdown")],
        Action::new("mr.comment", "Comment")
            .icon("send")
            .param("iid", iid),
    ));
    Ok(ui::stack(children))
}

pub const AI_INSTRUCTIONS: &str = "Write a merge request title and description for the changes below, from their commits and diff. \
Answer with the title alone on the first line, a blank line, then the description in GitLab markdown: what changed and why, in a \
few short paragraphs or a list, and anything a reviewer should check. Don't invent what the changes don't show.";

/// What the AI is sent: the branches, the commits' messages, and each file's diff, cut to fit.
pub fn ai_text(mr: &Value, commits: &Value, diffs: &Value) -> String {
    let mut out = format!(
        "Branch {} into {}.\n\nCommits:\n",
        text(mr, "/source_branch"),
        text(mr, "/target_branch")
    );
    for commit in list(commits, "") {
        out.push_str(&format!(
            "- {}\n",
            text(commit, "/message").trim().replace('\n', "\n  ")
        ));
    }
    out.push_str("\nDiff:\n");
    for file in list(diffs, "") {
        let diff: String = text(file, "/diff").chars().take(20_000).collect();
        out.push_str(&format!("--- {}\n{diff}\n", text(file, "/new_path")));
        if out.len() > 120_000 {
            out.push_str("\n(The rest of the diff was left out.)\n");
            break;
        }
    }
    out
}

/// A draft's title and description from what the AI wrote, its description's lines that GitLab would run as quick
/// actions escaped, since nobody typed them.
pub fn read_draft(written: &str) -> (String, String) {
    let written = written.trim();
    let (first, rest) = written.split_once('\n').unwrap_or((written, ""));
    let title = first
        .trim()
        .trim_start_matches('#')
        .trim()
        .trim_start_matches("Title:")
        .trim()
        .trim_matches(['*', '"'])
        .trim()
        .to_string();
    (title, as_text(rest.trim()))
}

fn done(text: String) -> ActionResult {
    ActionResult::refresh().with_message(text, "success")
}

/// Answers the merge request actions; `None` for another.
pub fn action(
    gl: &GitLab,
    project: &Project,
    request: &ActionRequest,
) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let mr_api = |iid: u64, path: &str| project.api(&format!("merge_requests/{iid}{path}"));
    let body = || {
        let body = form_raw(request, "body");
        if body.trim().is_empty() {
            Err(Error::new("Write the comment first."))
        } else {
            Ok(body)
        }
    };
    let discussion = || {
        let id = param(p, "discussion");
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            Ok(id)
        } else {
            Err(Error::new("Which thread?"))
        }
    };
    Ok(Some(match request.action.as_str() {
        "mr.refresh" => ActionResult::refresh(),
        "mr.approve" => {
            let iid = iid_param(p)?;
            gl.post(mr_api(iid, "/approve"), &json!({}))?;
            done(format!("Approved !{iid}."))
        }
        "mr.comment" => {
            let iid = iid_param(p)?;
            // (Typed by the user, so a quick action in it is theirs to run)
            gl.post(mr_api(iid, "/notes"), &json!({ "body": body()? }))?;
            done(format!("Commented on !{iid}."))
        }
        "mr.reply" => {
            let iid = iid_param(p)?;
            gl.post(
                mr_api(iid, &format!("/discussions/{}/notes", discussion()?)),
                &json!({ "body": body()? }),
            )?;
            done(String::from("Replied."))
        }
        "mr.resolve" => {
            let iid = iid_param(p)?;
            let resolved = p.get("resolved").is_some_and(|v| v == true || v == "true");
            gl.put(
                mr_api(iid, &format!("/discussions/{}", discussion()?)),
                &json!({ "resolved": resolved }),
            )?;
            done(String::from(if resolved {
                "Resolved the thread."
            } else {
                "The thread is open again."
            }))
        }
        "mr.line" => {
            let iid = iid_param(p)?;
            let path = param(p, "path");
            let side = if form(request, "side") == "old" {
                "old"
            } else {
                "new"
            };
            let line: u64 = form(request, "line")
                .parse()
                .map_err(|_| Error::new("Which line? Write its number."))?;
            let note = body()?;
            let mr = gl.get(mr_api(iid, ""))?;
            let diffs = gl.get(mr_api(iid, "/diffs?per_page=100"))?;
            let file = list(&diffs, "")
                .iter()
                .find(|f| text(f, "/new_path") == path)
                .ok_or_else(|| Error(format!("{path} isn't changed in !{iid} any more.")))?;
            let (old_line, new_line) =
                line_pair(&text(file, "/diff"), side, line).ok_or_else(|| {
                    Error(format!(
                        "Line {line} isn't in the diff of {path}. Comment on a line the diff shows."
                    ))
                })?;
            let mut position = json!({
                "position_type": "text",
                "base_sha": text(&mr, "/diff_refs/base_sha"),
                "start_sha": text(&mr, "/diff_refs/start_sha"),
                "head_sha": text(&mr, "/diff_refs/head_sha"),
                "old_path": text(file, "/old_path"),
                "new_path": path,
            });
            if let Some(old_line) = old_line {
                position["old_line"] = json!(old_line);
            }
            if let Some(new_line) = new_line {
                position["new_line"] = json!(new_line);
            }
            gl.post(
                mr_api(iid, "/discussions"),
                &json!({ "body": note, "position": position }),
            )?;
            done(format!("Commented on line {line} of {path}."))
        }
        "mr.merge" => {
            let iid = iid_param(p)?;
            // (Decided from the merge request as it is now, not as the page drew it)
            let mr = gl.get(mr_api(iid, ""))?;
            let status = pipeline_status(&mr);
            let mut merge = json!({});
            let sha = param(p, "sha");
            if !sha.is_empty() {
                merge["sha"] = json!(sha);
            }
            let message = if status == "failed" || status == "canceled" {
                return Ok(Some(ActionResult::refresh().with_message(
                    format!("!{iid}'s pipeline {status}, so it isn't merged."),
                    "warning",
                )));
            } else if running(&status) {
                merge["merge_when_pipeline_succeeds"] = json!(true);
                format!("!{iid} merges once its pipeline passes.")
            } else {
                format!("Merged !{iid}.")
            };
            gl.put(mr_api(iid, "/merge"), &merge)?;
            done(message)
        }
        "mr.cancel_merge" => {
            let iid = iid_param(p)?;
            gl.post(
                mr_api(iid, "/cancel_merge_when_pipeline_succeeds"),
                &json!({}),
            )?;
            done(format!("!{iid} won't merge on its own."))
        }
        "mr.edit" => {
            let iid = iid_param(p)?;
            let title = form(request, "title");
            if title.is_empty() {
                return Ok(Some(
                    ActionResult::default()
                        .with_message("Give the merge request a title.", "warning"),
                ));
            }
            gl.put(
                mr_api(iid, ""),
                &json!({ "title": title, "description": form_raw(request, "description") }),
            )?;
            gl.host.store_set(&draft_key(project, iid), None)?;
            done(format!("Saved !{iid}."))
        }
        "mr.ai" => {
            let iid = iid_param(p)?;
            let mr = gl.get(mr_api(iid, ""))?;
            let commits = gl.get(mr_api(iid, "/commits?per_page=100"))?;
            let diffs = gl.get(mr_api(iid, "/diffs?per_page=100"))?;
            let (title, body) = read_draft(
                &gl.host
                    .ai_write(AI_INSTRUCTIONS, &ai_text(&mr, &commits, &diffs))?,
            );
            if title.is_empty() && body.is_empty() {
                return Ok(Some(ActionResult::default().with_message(
                    "The AI wrote nothing. Try again, or write it yourself.",
                    "warning",
                )));
            }
            gl.host.store_set(
                &draft_key(project, iid),
                Some(json!({ "title": title, "body": body })),
            )?;
            ActionResult::refresh().with_message(
                "The draft is in the form. Check it, then save it.",
                "success",
            )
        }
        "mr.discard" => {
            let iid = iid_param(p)?;
            gl.host.store_set(&draft_key(project, iid), None)?;
            done(String::from("Cleared the draft."))
        }
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GitLabPlugin;
    use crate::testing::FakeHost;

    fn ask(action: &str, params: Value, form: Value) -> ActionRequest {
        ActionRequest {
            page: String::from("merge-request"),
            action: action.to_string(),
            params: params.as_object().unwrap().clone(),
            form: form.as_object().unwrap().clone(),
            ..Default::default()
        }
    }

    const DIFF: &str =
        "@@ -1,3 +1,4 @@\n fn main() {\n-    old();\n+    new();\n+    more();\n }\n";

    fn mr(status: &str) -> Value {
        json!({ "iid": 4, "title": "Add login", "state": "opened", "source_branch": "login", "target_branch": "main", "sha": "abc", "author": { "id": 8, "name": "Sam" },
            "web_url": "https://gitlab.com/acme/shop/-/merge_requests/4", "head_pipeline": { "id": 70, "status": status }, "description": "Adds it",
            "diff_refs": { "base_sha": "b1", "start_sha": "s1", "head_sha": "h1" } })
    }

    fn open_mr(host: &FakeHost, status: &str) {
        host.answer("GET", "user", 200, json!({ "id": 7 }));
        host.answer("GET", "merge_requests/4", 200, mr(status));
        host.answer("GET", "merge_requests/4/commits", 200, json!([{ "short_id": "abc1234", "title": "Add login", "message": "Add login\n\n/close the old path", "author_name": "Sam" }]));
        host.answer(
            "GET",
            "merge_requests/4/diffs",
            200,
            json!([{ "old_path": "src/main.rs", "new_path": "src/main.rs", "diff": DIFF }]),
        );
        host.answer("GET", "merge_requests/4/discussions", 200, json!([
            { "id": "d1", "notes": [{ "body": "Why new?", "author": { "name": "Ana" }, "resolvable": true, "resolved": false, "position": { "new_path": "src/main.rs", "old_path": "src/main.rs", "new_line": 2, "old_line": null } }] },
            { "id": "d2", "notes": [{ "body": "Looks good overall", "author": { "name": "Lee" }, "resolvable": false }] },
            { "id": "d3", "notes": [{ "body": "changed the description", "system": true }] },
        ]));
    }

    /// Lines are counted from each hunk's header, on the side each is on; an unchanged line has both numbers.
    #[test]
    fn diff_lines_know_their_numbers_on_each_side() {
        assert_eq!(
            line_pair(DIFF, "new", 2),
            Some((None, Some(2))),
            "an added line"
        );
        assert_eq!(
            line_pair(DIFF, "old", 2),
            Some((Some(2), None)),
            "a removed line"
        );
        assert_eq!(
            line_pair(DIFF, "new", 4),
            Some((Some(3), Some(4))),
            "an unchanged line has both"
        );
        assert_eq!(line_pair(DIFF, "new", 40), None);
        let thread = Thread {
            id: String::from("d1"),
            line: Some(2),
            side: String::from("new"),
            ..Default::default()
        };
        let outdated = Thread {
            id: String::from("d9"),
            line: Some(99),
            ..Default::default()
        };
        let (parts, unplaced) = interleave(DIFF, &[&thread, &outdated]);
        assert_eq!(
            parts,
            vec![
                Part::Code(String::from(
                    "@@ -1,3 +1,4 @@\n fn main() {\n-    old();\n+    new();\n"
                )),
                Part::Threads(vec![0]),
                Part::Code(String::from("+    more();\n }\n"))
            ]
        );
        assert_eq!(unplaced, vec![1]);
    }

    /// The merge request shows its files' diffs with each thread beside its line, its other comments, and its commits;
    /// GitLab's own notes of what changed are left out.
    #[test]
    fn a_merge_request_shows_threads_beside_their_lines() {
        let host = FakeHost::connected();
        open_mr(&host, "success");
        let page = serde_json::to_string(
            &GitLabPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("merge-request"),
                        params: json!({ "iid": "4" }).as_object().unwrap().clone(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        let (new_line, thread, more) = (
            page.find("+    new();").unwrap(),
            page.find("Why new?").unwrap(),
            page.find("+    more();").unwrap(),
        );
        assert!(
            new_line < thread && thread < more,
            "the thread is beside line 2: {page}"
        );
        assert!(
            page.contains("Looks good overall") && !page.contains("changed the description"),
            "{page}"
        );
        assert!(
            page.contains("abc1234")
                && page.contains("mr.line")
                && page.contains("mr.reply")
                && page.contains("mr.resolve"),
            "{page}"
        );
        assert!(
            page.contains("\"label\":\"Merge\""),
            "the pipeline passed, so Merge: {page}"
        );
    }

    /// Comments, replies, resolving, and a comment on a line, with both line numbers for a line that didn't change.
    #[test]
    fn merge_requests_are_commented_on_by_line_and_thread() {
        let host = FakeHost::connected();
        open_mr(&host, "success");
        host.answer("POST", "merge_requests/4/notes", 201, json!({}));
        GitLabPlugin
            .action(
                &host,
                ask("mr.comment", json!({ "iid": 4 }), json!({ "body": "Nice" })),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "body": "Nice" }));
        host.answer(
            "POST",
            "merge_requests/4/discussions/d1/notes",
            201,
            json!({}),
        );
        GitLabPlugin
            .action(
                &host,
                ask(
                    "mr.reply",
                    json!({ "iid": 4, "discussion": "d1" }),
                    json!({ "body": "Because" }),
                ),
            )
            .unwrap();
        assert!(
            host.sent
                .borrow()
                .last()
                .unwrap()
                .url
                .ends_with("merge_requests/4/discussions/d1/notes")
        );
        assert!(
            GitLabPlugin
                .action(
                    &host,
                    ask(
                        "mr.reply",
                        json!({ "iid": 4, "discussion": "../x" }),
                        json!({ "body": "Because" })
                    )
                )
                .is_err(),
            "a thread is named by its id only"
        );
        host.answer("PUT", "merge_requests/4/discussions/d1", 200, json!({}));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "mr.resolve",
                    json!({ "iid": 4, "discussion": "d1", "resolved": true }),
                    json!({}),
                ),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "resolved": true }));
        host.answer("POST", "merge_requests/4/discussions", 201, json!({}));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "mr.line",
                    json!({ "iid": 4, "path": "src/main.rs" }),
                    json!({ "line": "4", "side": "new", "body": "Close it" }),
                ),
            )
            .unwrap();
        let sent = host.sent_body();
        assert_eq!(sent["body"], "Close it");
        assert_eq!(
            sent["position"],
            json!({ "position_type": "text", "base_sha": "b1", "start_sha": "s1", "head_sha": "h1", "old_path": "src/main.rs", "new_path": "src/main.rs", "old_line": 3, "new_line": 4 })
        );
        let missing = GitLabPlugin
            .action(
                &host,
                ask(
                    "mr.line",
                    json!({ "iid": 4, "path": "src/main.rs" }),
                    json!({ "line": "40", "side": "new", "body": "x" }),
                ),
            )
            .unwrap_err();
        assert!(missing.0.contains("isn't in the diff"), "{}", missing.0);
    }

    /// Merging: at once once the pipeline passed, set to merge when it does while it runs, and refused once it failed.
    #[test]
    fn merging_waits_for_the_pipeline_to_pass() {
        let host = FakeHost::connected();
        open_mr(&host, "success");
        host.answer("PUT", "merge_requests/4/merge", 200, json!({}));
        GitLabPlugin
            .action(
                &host,
                ask("mr.merge", json!({ "iid": 4, "sha": "abc" }), json!({})),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "sha": "abc" }));
        open_mr(&host, "running");
        let page = serde_json::to_string(
            &GitLabPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("merge-request"),
                        params: json!({ "iid": 4 }).as_object().unwrap().clone(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(page.contains("Merge when the pipeline passes"), "{page}");
        GitLabPlugin
            .action(
                &host,
                ask("mr.merge", json!({ "iid": 4, "sha": "abc" }), json!({})),
            )
            .unwrap();
        assert_eq!(
            host.sent_body(),
            json!({ "sha": "abc", "merge_when_pipeline_succeeds": true })
        );
        open_mr(&host, "failed");
        let sent_before = host.sent.borrow().len();
        let refused = GitLabPlugin
            .action(&host, ask("mr.merge", json!({ "iid": 4 }), json!({})))
            .unwrap();
        assert_eq!(refused.message.unwrap().theme, "warning");
        assert!(
            host.sent.borrow()[sent_before..]
                .iter()
                .all(|r| r.method == "GET"),
            "nothing merged"
        );
    }

    /// The AI drafts the title and description from the commits and diff; the draft fills the form, its quick-action
    /// lines escaped, until saved, which clears it.
    #[test]
    fn the_title_and_description_are_drafted_by_ai() {
        let host = FakeHost::connected();
        open_mr(&host, "success");
        *host.ai.borrow_mut() = Some(String::from(
            "Title: Add the login page\n\nAdds a login page.\n/merge\n/assign @me",
        ));
        GitLabPlugin
            .action(&host, ask("mr.ai", json!({ "iid": 4 }), json!({})))
            .unwrap();
        let (instructions, asked) = host.ai_asked.borrow()[0].clone();
        assert_eq!(instructions, AI_INSTRUCTIONS);
        assert!(
            asked.contains("Branch login into main")
                && asked.contains("/close the old path")
                && asked.contains("+    new();"),
            "{asked}"
        );
        let kept = host.store.borrow()["mr-draft:acme/shop!4"].clone();
        assert_eq!(
            kept,
            json!({ "title": "Add the login page", "body": "Adds a login page.\n\\/merge\n\\/assign @me" })
        );
        let page = serde_json::to_string(
            &GitLabPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("merge-request"),
                        params: json!({ "iid": 4 }).as_object().unwrap().clone(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(
            page.contains("a draft written with AI") && page.contains("Add the login page"),
            "{page}"
        );
        host.answer("PUT", "merge_requests/4", 200, json!({}));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "mr.edit",
                    json!({ "iid": 4 }),
                    json!({ "title": "Add the login page", "description": "Adds a login page." }),
                ),
            )
            .unwrap();
        assert_eq!(
            host.sent_body(),
            json!({ "title": "Add the login page", "description": "Adds a login page." })
        );
        assert!(
            !host.store.borrow().contains_key("mr-draft:acme/shop!4"),
            "saved, so the draft is gone"
        );
        *host.ai.borrow_mut() = None;
        assert!(
            GitLabPlugin
                .action(&host, ask("mr.ai", json!({ "iid": 4 }), json!({})))
                .is_err(),
            "AI off: an error to show"
        );
    }
}
