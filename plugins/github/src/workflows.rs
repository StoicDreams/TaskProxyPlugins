//! Actions: workflow runs by branch and workflow, a run's jobs and steps, a job's log searched with its failed steps
//! first, re-running failed jobs, cancelling a run, and starting a workflow with its `workflow_dispatch` inputs.
use crate::cache;
use crate::client::GitHub;
use crate::logs;
use crate::pulls::run_badge;
use crate::repo::{self, Slug};
use crate::util::{
    duration, encode, encode_path, fence, form, form_bool, list, number, param, params, text, when,
};
use crate::yaml::{self, Kind};
use crate::{go_to, open_on_github, side};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Column, Field, FieldKind, Node, TableRow};
use taskproxy_plugin_sdk::{ActionRequest, ActionResult, Error, Map, Result, Value, json};

const PER_PAGE: u64 = 25;
/// Lines shown of each step of a log, its last ones, so a long log stays quick to draw.
const LINES_SHOWN: usize = 1000;

fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 250
        && !branch.contains("..")
        && branch
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && !"~^:?*[\\".contains(c))
}

fn id_param(page_params: &Map<String, Value>, name: &str, what: &str) -> Result<u64> {
    let given = param(page_params, name);
    number(&given).ok_or_else(|| Error(format!("'{}' is not {}.", given, what)))
}

/// Workflow runs, by branch and workflow, a page at a time.
pub fn runs(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let workflows = cache::workflows(github, &slug)?;
    let branch = Some(param(page_params, "branch"))
        .filter(|branch| valid_branch(branch))
        .unwrap_or_default();
    let workflow = number(&param(page_params, "workflow"))
        .filter(|id| workflows.iter().any(|(w, ..)| w == id));
    let page = number(&param(page_params, "page")).unwrap_or(1);
    let mut query = format!("per_page={}&page={}", PER_PAGE, page);
    if !branch.is_empty() {
        query.push_str(&format!("&branch={}", encode(&branch)));
    }
    let path = match workflow {
        Some(id) => slug.api(&format!("actions/workflows/{}/runs?{}", id, query)),
        None => slug.api(&format!("actions/runs?{}", query)),
    };
    let found = github.get(&path)?;
    let total = found
        .get("total_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let now = github.host.now_ms()?;
    let mut workflow_choices = vec![Choice::new("", "Every workflow")];
    workflow_choices.extend(
        workflows
            .iter()
            .map(|(id, name, _)| Choice::new(id.to_string(), name.clone())),
    );
    let mut children = Vec::new();
    if let Some(picker) = context.picker("actions") {
        children.push(picker);
    }
    let current = context.repo.branch.clone().unwrap_or_default();
    let workflow_text = workflow.map(|id| id.to_string()).unwrap_or_default();
    let mut buttons = Vec::new();
    if !current.is_empty() && current != branch {
        buttons.push(ui::button(
            go_to(
                format!("Runs on {}", current),
                "actions",
                &[
                    ("repo", &slug.text()),
                    ("branch", &current),
                    ("workflow", &workflow_text),
                ],
            ),
            "secondary",
        ));
    }
    children.push(Node::Form {
        fields: vec![
            Field::new(FieldKind::Text, "branch", "Branch")
                .value(branch.clone())
                .placeholder("Every branch"),
            Field::new(FieldKind::Select, "workflow", "Workflow")
                .options(workflow_choices.clone())
                .value(workflow_text.clone()),
        ],
        submit: Action::new("runs.search", "Refresh")
            .icon("refresh")
            .param("repo", slug.text()),
        cancel: None,
        buttons,
        children: Vec::new(),
        inline: true,
        changed: Some(
            Action::new("runs.search", "Show")
                .icon("magnifying-glass")
                .param("repo", slug.text()),
        ),
    });
    let rows: Vec<TableRow> = list(&found, "/workflow_runs")
        .iter()
        .map(|run| {
            let (label, theme) = run_badge(&text(run, "/status"), &text(run, "/conclusion"));
            let id = text(run, "/id");
            let took = if text(run, "/status") == "completed" {
                duration(&text(run, "/run_started_at"), &text(run, "/updated_at"))
            } else {
                String::new()
            };
            TableRow {
                cells: vec![
                    ui::badge(label, theme),
                    ui::text(text(run, "/name")),
                    Node::Clip {
                        text: format!(
                            "{} #{}",
                            text(run, "/display_title"),
                            text(run, "/run_number")
                        ),
                        max: 60,
                        tip: 200,
                        action: None,
                        always: false,
                        muted: false,
                        theme: String::new(),
                    },
                    ui::text(text(run, "/head_branch")),
                    ui::muted(text(run, "/event").replace('_', " ")),
                    ui::muted(when(&text(run, "/run_started_at"), now)),
                    ui::muted(took),
                ],
                action: Some(side(
                    format!("Open run {}", id),
                    "run",
                    &[("repo", &slug.text()), ("run", &id)],
                )),
                theme: if theme == "danger" {
                    "danger".into()
                } else {
                    String::new()
                },
            }
        })
        .collect();
    if rows.is_empty() {
        children.push(ui::empty(if branch.is_empty() {
            "No workflow runs yet. Start one below, or push to a branch a workflow runs on."
                .to_string()
        } else {
            format!(
                "No workflow runs on {}. Try every branch, or start one below.",
                branch
            )
        }));
    } else {
        children.push(Node::Table {
            columns: [
                "Result", "Workflow", "Run", "Branch", "Event", "Started", "Took",
            ]
            .into_iter()
            .map(Column::from)
            .collect(),
            rows,
            angled: false,
        });
    }
    let pages = total.div_ceil(PER_PAGE).max(1);
    let mut paging = Vec::new();
    let at = |n: u64, label: &str| {
        ui::link(
            label.to_string(),
            go_to(
                label,
                "actions",
                &[
                    ("repo", &slug.text()),
                    ("branch", &branch),
                    ("workflow", &workflow_text),
                    ("page", &n.to_string()),
                ],
            ),
        )
    };
    if page > 1 {
        paging.push(at(page - 1, "Previous page"));
    }
    paging.push(ui::muted(format!(
        "Page {} of {} ({} runs)",
        page.min(pages),
        pages,
        total
    )));
    if page < pages {
        paging.push(at(page + 1, "Next page"));
    }
    children.push(ui::row(paging));
    let startable: Vec<Choice> = workflows
        .iter()
        .map(|(id, name, _)| Choice::new(id.to_string(), name.clone()))
        .collect();
    if !startable.is_empty() {
        children.push(ui::heading("Run a workflow", 3));
        children.push(Node::Form {
            fields: vec![
                Field::new(FieldKind::Select, "workflow", "Workflow")
                    .options(startable)
                    .value(workflow_text.clone())
                    .required(),
            ],
            submit: Action::new("dispatch.open", "Choose inputs")
                .icon("rocket")
                .param("repo", slug.text()),
            cancel: None,
            buttons: Vec::new(),
            children: Vec::new(),
            inline: true,
            changed: None,
        });
    }
    Ok(ui::stack(children))
}

/// One run: its jobs and their steps, with re-running and cancelling.
pub fn run(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let id = id_param(page_params, "run", "a workflow run")?;
    let run = github.get(&slug.api(&format!("actions/runs/{}", id)))?;
    let jobs = github.get(&slug.api(&format!(
        "actions/runs/{}/jobs?per_page=100&filter=latest",
        id
    )))?;
    let now = github.host.now_ms()?;
    let status = text(&run, "/status");
    let conclusion = text(&run, "/conclusion");
    let (label, theme) = run_badge(&status, &conclusion);
    let name = format!("{} #{}", text(&run, "/name"), text(&run, "/run_number"));
    let mut toolbar = Vec::new();
    if let Some(open) = open_on_github(&text(&run, "/html_url")) {
        toolbar.push(open);
    }
    toolbar.push(ui::button(
        Action::new("run.refresh", "Refresh").icon("refresh"),
        "",
    ));
    let act = |action: &str, label: &str, icon: &str, question: String| {
        ui::button(
            Action::new(action, label)
                .icon(icon)
                .param("repo", slug.text())
                .param("run", id.to_string())
                .confirm(question),
            "secondary",
        )
    };
    if status == "completed" {
        if ["failure", "cancelled", "timed_out", "startup_failure"].contains(&conclusion.as_str()) {
            toolbar.push(act(
                "run.rerun-failed",
                "Re-run failed jobs",
                "repeat",
                format!("Re-run the failed jobs of {}?", name),
            ));
        }
        toolbar.push(act(
            "run.rerun",
            "Re-run all jobs",
            "repeat",
            format!("Re-run every job of {}?", name),
        ));
    } else {
        toolbar.push(act(
            "run.cancel",
            "Cancel run",
            "stop",
            format!("Cancel {}? Jobs still running are stopped.", name),
        ));
    }
    let mut children = vec![
        ui::row(vec![ui::badge(label, theme), ui::heading(name.clone(), 2)]),
        ui::muted(format!(
            "{} · {} · {} · started {}",
            text(&run, "/display_title"),
            text(&run, "/head_branch"),
            text(&run, "/event").replace('_', " "),
            when(&text(&run, "/run_started_at"), now)
        )),
        ui::toolbar(toolbar),
    ];
    let jobs = list(&jobs, "/jobs");
    if jobs.is_empty() {
        children.push(ui::empty(
            "This run has no jobs yet. Refresh once GitHub starts it.",
        ));
    }
    for job in jobs {
        let (label, theme) = run_badge(&text(job, "/status"), &text(job, "/conclusion"));
        let job_id = text(job, "/id");
        let steps: Vec<TableRow> = list(job, "/steps")
            .iter()
            .map(|step| {
                let (label, theme) = run_badge(&text(step, "/status"), &text(step, "/conclusion"));
                TableRow {
                    cells: vec![
                        ui::muted(text(step, "/number")),
                        ui::text(text(step, "/name")),
                        ui::badge(label, theme),
                        ui::muted(duration(
                            &text(step, "/started_at"),
                            &text(step, "/completed_at"),
                        )),
                    ],
                    action: None,
                    theme: if theme == "danger" {
                        "danger".into()
                    } else {
                        String::new()
                    },
                }
            })
            .collect();
        let mut part = vec![ui::toolbar(vec![ui::button(
            go_to(
                "Show log",
                "log",
                &[("repo", &slug.text()), ("job", &job_id)],
            )
            .icon("terminal"),
            "secondary",
        )])];
        part.push(if steps.is_empty() {
            ui::empty("No steps yet.")
        } else {
            Node::Table {
                columns: vec!["#".into(), "Step".into(), "Result".into(), "Took".into()],
                rows: steps,
                angled: false,
            }
        });
        children.push(Node::Section {
            key: format!("job:{}", text(job, "/name")),
            title: text(job, "/name"),
            subtitle: Some({
                let took = duration(&text(job, "/started_at"), &text(job, "/completed_at"));
                if took.is_empty() {
                    label.clone()
                } else {
                    format!("{}, {}", label, took)
                }
            }),
            open: theme == "danger" || label == "Running",
            children: part,
        });
    }
    Ok(ui::stack(children))
}

/// A job's log, its failed steps first, searchable.
pub fn log(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let id = id_param(page_params, "job", "a job")?;
    let job = github.get(&slug.api(&format!("actions/jobs/{}", id)))?;
    let query = param(page_params, "q");
    let mut children = vec![
        ui::heading(text(&job, "/name"), 2),
        ui::toolbar(vec![ui::button(
            go_to(
                "Back to the run",
                "run",
                &[("repo", &slug.text()), ("run", &text(&job, "/run_id"))],
            )
            .icon("arrow"),
            "secondary",
        )]),
        Node::Form {
            fields: vec![
                Field::new(FieldKind::Text, "q", "Search the log")
                    .value(query.clone())
                    .placeholder("error"),
            ],
            submit: Action::new("log.search", "Search")
                .icon("magnifying-glass")
                .param("repo", slug.text())
                .param("job", id.to_string()),
            cancel: None,
            buttons: Vec::new(),
            children: Vec::new(),
            inline: true,
            changed: None,
        },
    ];
    if text(&job, "/status") != "completed" {
        children.push(ui::notice(
            "The job is still running, so its log is not ready. Refresh once it finishes.",
            "info",
        ));
        return Ok(ui::stack(children));
    }
    let log = github.redirected_text(&slug.api(&format!("actions/jobs/{}/logs", id)))?;
    let sections = logs::parse(&log);
    if query.is_empty() {
        for section in logs::failed_first(&sections) {
            let shown: Vec<&(usize, String)> = section
                .lines
                .iter()
                .rev()
                .take(LINES_SHOWN)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            let mut part = Vec::new();
            if shown.len() < section.lines.len() {
                part.push(ui::muted(format!(
                    "Showing the last {} of {} lines. Search to find the others.",
                    shown.len(),
                    section.lines.len()
                )));
            }
            let body: Vec<&str> = shown.iter().map(|(_, text)| text.as_str()).collect();
            part.push(ui::markdown(fence(&body.join("\n"), "")));
            children.push(Node::Section {
                key: format!("log:{}", section.title),
                title: section.title.clone(),
                subtitle: Some(if section.failed {
                    "failed".into()
                } else {
                    format!("{} lines", section.lines.len())
                }),
                open: section.failed,
                children: part,
            });
        }
    } else {
        let found = logs::search(&sections, &query);
        let count: usize = found.iter().map(|(_, lines)| lines.len()).sum();
        if found.is_empty() {
            children.push(ui::empty(format!(
                "No lines contain '{}'. Try fewer words.",
                query
            )));
        } else {
            children.push(ui::muted(format!(
                "{} {} '{}'.",
                count,
                if count == 1 {
                    "line contains"
                } else {
                    "lines contain"
                },
                query
            )));
        }
        for (section, lines) in found {
            let body: Vec<String> = lines
                .iter()
                .take(LINES_SHOWN)
                .map(|(n, text)| format!("{:>5}  {}", n, text))
                .collect();
            children.push(Node::Section {
                key: format!("log-search:{}", section.title),
                title: section.title.clone(),
                subtitle: Some(format!("{} found", lines.len())),
                open: true,
                children: vec![ui::markdown(fence(&body.join("\n"), ""))],
            });
        }
    }
    Ok(ui::stack(children))
}

/// The workflow to start, and its file.
fn workflow_of(github: &GitHub, slug: &Slug, id: u64) -> Result<(String, String)> {
    if let Some((_, name, path)) = cache::workflows(github, slug)?
        .into_iter()
        .find(|(w, ..)| *w == id)
    {
        return Ok((name, path));
    }
    let workflow = github.get(&slug.api(&format!("actions/workflows/{}", id)))?;
    Ok((text(&workflow, "/name"), text(&workflow, "/path")))
}

/// Starting a workflow: its `workflow_dispatch` inputs as a form.
pub fn dispatch(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let id = id_param(page_params, "workflow", "a workflow")?;
    let (name, path) = workflow_of(github, &slug, id)?;
    let info = cache::repo_info(github, &slug)?;
    let asked = param(page_params, "ref");
    let reference = if valid_branch(&asked) {
        asked
    } else {
        context
            .repo
            .branch
            .clone()
            .filter(|branch| valid_branch(branch))
            .unwrap_or(info.default_branch.clone())
    };
    let file_path = |at: &str| {
        slug.api(&format!(
            "contents/{}?ref={}",
            encode_path(&path),
            encode(at)
        ))
    };
    // A branch that isn't pushed has no file on GitHub, so the default branch's is read instead.
    let source = match github.file_text(&file_path(&reference))? {
        Some(source) => Some(source),
        None if reference != info.default_branch => {
            github.file_text(&file_path(&info.default_branch))?
        }
        None => None,
    };
    let mut children = vec![
        ui::heading(format!("Run {}", name), 2),
        ui::muted(path.clone()),
    ];
    let Some(source) = source else {
        children.push(ui::notice(
            format!("GitHub has no {} to read. Push it, then try again.", path),
            "warning",
        ));
        return Ok(ui::stack(children));
    };
    let Some(inputs) = yaml::dispatch_inputs(&source) else {
        children.push(ui::notice(
            format!("{} can't be started by hand: its file has no workflow_dispatch trigger. Add one to start it from here.", name),
            "info",
        ));
        return Ok(ui::stack(children));
    };
    let mut fields = vec![
        Field::new(FieldKind::Text, "ref", "Branch or tag")
            .value(reference)
            .required()
            .help("The workflow file and the code are taken from here."),
    ];
    let mut environments: Option<Vec<Choice>> = None;
    let mut booleans = Vec::new();
    for input in &inputs {
        let label = input.name.replace(['-', '_'], " ");
        let mut field = match input.kind {
            Kind::Boolean => {
                booleans.push(input.name.clone());
                Field::new(FieldKind::Checkbox, &format!("input.{}", input.name), label)
                    .value(input.default == "true")
            }
            Kind::Choice => Field::new(FieldKind::Select, &format!("input.{}", input.name), label)
                .options(
                    input
                        .options
                        .iter()
                        .map(|option| Choice::new(option.clone(), option.clone()))
                        .collect(),
                )
                .value(if input.default.is_empty() {
                    input.options.first().cloned().unwrap_or_default()
                } else {
                    input.default.clone()
                }),
            Kind::Number => Field::new(FieldKind::Number, &format!("input.{}", input.name), label)
                .value(input.default.clone()),
            Kind::Environment => {
                if environments.is_none() {
                    environments = Some(
                        github
                            .get(&slug.api("environments?per_page=100"))
                            .map(|found| {
                                list(&found, "/environments")
                                    .iter()
                                    .map(|e| Choice::new(text(e, "/name"), text(e, "/name")))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    );
                }
                let choices = environments.clone().unwrap_or_default();
                if choices.is_empty() {
                    Field::new(FieldKind::Text, &format!("input.{}", input.name), label)
                        .value(input.default.clone())
                } else {
                    let mut with_none = if input.required {
                        Vec::new()
                    } else {
                        vec![Choice::new("", "None")]
                    };
                    with_none.extend(choices);
                    Field::new(FieldKind::Select, &format!("input.{}", input.name), label)
                        .options(with_none)
                        .value(input.default.clone())
                }
            }
            Kind::String => Field::new(FieldKind::Text, &format!("input.{}", input.name), label)
                .value(input.default.clone()),
        };
        if input.required && input.kind != Kind::Boolean {
            field = field.required();
        }
        if !input.description.is_empty() {
            field = field.help(input.description.replace('\n', " "));
        }
        fields.push(field);
    }
    if inputs.is_empty() {
        children.push(ui::muted("It takes no inputs."));
    }
    let mut start = Action::new("dispatch.run", format!("Run {}", name))
        .icon("rocket")
        .param("repo", slug.text())
        .param("workflow", id.to_string())
        .param("name", name.clone())
        .param("booleans", json!(booleans))
        .confirm(format!("Start {} on the branch or tag above?", name));
    start.params.insert(
        "inputs".into(),
        json!(
            inputs
                .iter()
                .map(|input| input.name.clone())
                .collect::<Vec<_>>()
        ),
    );
    children.push(ui::form(fields, start));
    Ok(ui::stack(children))
}

fn names_param(request: &ActionRequest, name: &str) -> Vec<String> {
    match request.params.get(name) {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

pub fn action(github: &GitHub, request: &ActionRequest) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let slug = || -> Result<Slug> { Ok(repo::context(github.host, p)?.slug().clone()) };
    let result = match request.action.as_str() {
        "runs.search" => {
            let branch = form(request, "branch");
            if !branch.is_empty() && !valid_branch(&branch) {
                return Ok(Some(ActionResult::default().with_message(
                    format!("'{}' is not a branch name.", branch),
                    "warning",
                )));
            }
            ActionResult::navigate(
                "actions",
                params(&[
                    ("repo", &slug()?.text()),
                    ("branch", &branch),
                    ("workflow", &form(request, "workflow")),
                ]),
            )
        }
        "run.refresh" => ActionResult::refresh(),
        "run.rerun-failed" | "run.rerun" | "run.cancel" => {
            let (slug, id) = (slug()?, id_param(p, "run", "a workflow run")?);
            let (path, done) = match request.action.as_str() {
                "run.rerun-failed" => ("rerun-failed-jobs", "The failed jobs are running again."),
                "run.rerun" => ("rerun", "Every job is running again."),
                _ => (
                    "cancel",
                    "Cancelling the run. It stops once its running steps end.",
                ),
            };
            github.post(
                &slug.api(&format!("actions/runs/{}/{}", id, path)),
                &json!({}),
            )?;
            ActionResult::refresh().with_message(done, "success")
        }
        "log.search" => ActionResult::navigate(
            "log",
            params(&[
                ("repo", &slug()?.text()),
                ("job", &id_param(p, "job", "a job")?.to_string()),
                ("q", &form(request, "q")),
            ]),
        ),
        "dispatch.open" => {
            let Some(id) = number(&form(request, "workflow")) else {
                return Ok(Some(
                    ActionResult::default().with_message("Choose a workflow first.", "warning"),
                ));
            };
            ActionResult::navigate(
                "dispatch",
                params(&[("repo", &slug()?.text()), ("workflow", &id.to_string())]),
            )
        }
        "dispatch.run" => {
            let (slug, id) = (slug()?, id_param(p, "workflow", "a workflow")?);
            let reference = form(request, "ref");
            if !valid_branch(&reference) {
                return Ok(Some(
                    ActionResult::default()
                        .with_message("Name the branch or tag to run it on.", "warning"),
                ));
            }
            let booleans = names_param(request, "booleans");
            let mut inputs = Map::new();
            for name in names_param(request, "inputs") {
                let field = format!("input.{}", name);
                let value = if booleans.contains(&name) {
                    form_bool(request, &field).to_string()
                } else {
                    form(request, &field)
                };
                // An input left empty takes its default from the workflow.
                if !value.is_empty() {
                    inputs.insert(name, json!(value));
                }
            }
            github.post(
                &slug.api(&format!("actions/workflows/{}/dispatches", id)),
                &json!({ "ref": reference, "inputs": inputs }),
            )?;
            let name = Some(param(p, "name"))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| "The workflow".into());
            ActionResult::navigate(
                "actions",
                params(&[
                    ("repo", &slug.text()),
                    ("branch", &reference),
                    ("workflow", &id.to_string()),
                ]),
            )
            .with_message(
                format!(
                    "Started {} on {}. It shows here once GitHub queues it.",
                    name, reference
                ),
                "success",
            )
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{FakeHost, act, action_named, render, shown};

    fn connected() -> FakeHost {
        let host = crate::issues::tests::connected();
        host.answer(
            "GET",
            "/repos/acme/app",
            200,
            json!({ "default_branch": "main" }),
        );
        host.answer("GET", "/repos/acme/app/actions/workflows", 200, json!({ "workflows": [
            { "id": 11, "name": "CI", "path": ".github/workflows/ci.yml", "state": "active" },
            { "id": 12, "name": "Release", "path": ".github/workflows/release.yml", "state": "active" }
        ] }));
        host
    }

    fn a_run(id: u64, conclusion: &str) -> Value {
        json!({ "id": id, "name": "CI", "display_title": "Fix the login timeout", "run_number": 41, "head_branch": "12-fix-login",
            "event": "pull_request", "status": "completed", "conclusion": conclusion, "run_started_at": "2026-11-11T16:00:00Z",
            "updated_at": "2026-11-11T16:04:30Z", "html_url": format!("https://github.com/acme/app/actions/runs/{}", id) })
    }

    #[test]
    fn runs_are_listed_by_branch_and_workflow() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/actions/workflows/11/runs",
            200,
            json!({ "total_count": 60, "workflow_runs": [a_run(501, "failure")] }),
        );
        let node = render(
            &host,
            "actions",
            json!({ "branch": "12-fix-login", "workflow": "11" }),
        )
        .unwrap();
        let text = shown(&node);
        assert!(host.sent_paths().contains(&"GET /repos/acme/app/actions/workflows/11/runs?per_page=25&page=1&branch=12-fix-login".to_string()), "{:?}", host.sent_paths());
        for expected in [
            "Failed",
            "Fix the login timeout #41",
            "pull request",
            "4m 30s",
            "Page 1 of 3 (60 runs)",
            "Next page",
        ] {
            assert!(text.contains(expected), "{} in {}", expected, text);
        }
        assert_eq!(
            action_named(&node, "side")["params"],
            json!({ "to": "run", "repo": "acme/app", "run": "501" })
        );
        // Every branch and workflow, when none is chosen; a branch from the address that isn't one is ignored.
        host.answer(
            "GET",
            "/repos/acme/app/actions/runs",
            200,
            json!({ "total_count": 0, "workflow_runs": [] }),
        );
        let empty = shown(&render(&host, "actions", json!({ "branch": "bad name" })).unwrap());
        assert!(empty.contains("No workflow runs yet."), "{}", empty);
        assert!(
            host.sent_paths()
                .last()
                .unwrap()
                .ends_with("/actions/runs?per_page=25&page=1")
        );
    }

    #[test]
    fn a_failed_run_offers_re_running_and_a_running_one_cancelling() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/actions/runs/501",
            200,
            a_run(501, "failure"),
        );
        host.answer("GET", "/repos/acme/app/actions/runs/501/jobs", 200, json!({ "jobs": [{
            "id": 9001, "name": "test", "status": "completed", "conclusion": "failure",
            "started_at": "2026-11-11T16:00:00Z", "completed_at": "2026-11-11T16:04:00Z",
            "steps": [
                { "number": 1, "name": "Set up job", "status": "completed", "conclusion": "success" },
                { "number": 2, "name": "Run cargo test", "status": "completed", "conclusion": "failure" }
            ] }] }));
        let node = render(&host, "run", json!({ "run": "501" })).unwrap();
        let text = shown(&node);
        assert!(
            text.contains("CI #41") && text.contains("Run cargo test"),
            "{}",
            text
        );
        assert_eq!(
            action_named(&node, "run.rerun-failed")["confirm"],
            "Re-run the failed jobs of CI #41?"
        );
        assert_eq!(
            action_named(&node, "go")["params"],
            json!({ "to": "log", "repo": "acme/app", "job": "9001" })
        );
        assert!(!text.contains("run.cancel"));
        let mut running = a_run(502, "");
        running["status"] = json!("in_progress");
        host.answer("GET", "/repos/acme/app/actions/runs/502", 200, running);
        host.answer(
            "GET",
            "/repos/acme/app/actions/runs/502/jobs",
            200,
            json!({ "jobs": [] }),
        );
        let node = render(&host, "run", json!({ "run": "502" })).unwrap();
        assert_eq!(
            action_named(&node, "run.cancel")["confirm"],
            "Cancel CI #41? Jobs still running are stopped."
        );
        assert!(render(&host, "run", json!({ "run": "../x" })).is_err());
    }

    #[test]
    fn re_running_and_cancelling_send_their_requests() {
        let host = connected();
        host.answer(
            "POST",
            "/repos/acme/app/actions/runs/501/rerun-failed-jobs",
            201,
            json!({}),
        );
        host.answer(
            "POST",
            "/repos/acme/app/actions/runs/502/cancel",
            202,
            json!({}),
        );
        let rerun = act(
            &host,
            "run",
            "run.rerun-failed",
            json!({ "repo": "acme/app", "run": "501" }),
            json!({}),
        )
        .unwrap();
        assert!(rerun.refresh);
        act(
            &host,
            "run",
            "run.cancel",
            json!({ "repo": "acme/app", "run": "502" }),
            json!({}),
        )
        .unwrap();
        assert_eq!(
            host.sent_paths(),
            vec![
                "POST /repos/acme/app/actions/runs/501/rerun-failed-jobs",
                "POST /repos/acme/app/actions/runs/502/cancel"
            ]
        );
    }

    const LOG: &str = "2026-11-11T10:00:00.0000000Z Runner\n2026-11-11T10:00:01.0000000Z ##[group]Run cargo test\n2026-11-11T10:00:01.1000000Z ##[endgroup]\n2026-11-11T10:00:30.0000000Z test login ... FAILED\n2026-11-11T10:00:31.0000000Z ##[error]Process completed with exit code 101.\n";

    #[test]
    fn a_log_shows_failed_steps_first_and_is_searched() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/actions/jobs/9001",
            200,
            json!({ "name": "test", "status": "completed", "run_id": 501 }),
        );
        host.answer_text("GET", "/repos/acme/app/actions/jobs/9001/logs", 200, LOG);
        let node = render(&host, "log", json!({ "job": "9001" })).unwrap();
        let text = shown(&node);
        assert!(
            text.find("Run cargo test").unwrap() < text.find("Set up job").unwrap(),
            "failed first: {}",
            text
        );
        assert!(text.contains("Error: Process completed with exit code 101."));
        assert!(
            host.sent
                .borrow()
                .iter()
                .any(|r| r.url.ends_with("/jobs/9001/logs")
                    && r.redirect.as_deref() == Some("follow"))
        );
        let found = shown(&render(&host, "log", json!({ "job": "9001", "q": "failed" })).unwrap());
        assert!(found.contains("1 line contains 'failed'."), "{}", found);
        assert!(found.contains("    4  test login ... FAILED"), "{}", found);
        assert!(!found.contains("Runner"));
        let searched = act(
            &host,
            "log",
            "log.search",
            json!({ "repo": "acme/app", "job": "9001" }),
            json!({ "q": "panic" }),
        )
        .unwrap();
        assert_eq!(searched.navigate.unwrap().params["q"], "panic");
    }

    const RELEASE: &str = "on:\n  workflow_dispatch:\n    inputs:\n      version:\n        description: The version\n        required: true\n      channel:\n        type: choice\n        options: [stable, beta]\n      dry-run:\n        type: boolean\n        default: true\n";

    #[test]
    fn starting_a_workflow_asks_for_its_inputs_and_sends_them() {
        let host = connected();
        host.answer_text(
            "GET",
            "/repos/acme/app/contents/.github/workflows/release.yml",
            200,
            RELEASE,
        );
        let node = render(&host, "dispatch", json!({ "workflow": "12" })).unwrap();
        let text = shown(&node);
        for expected in [
            "Run Release",
            "input.version",
            "The version",
            "input.channel",
            "\"stable\"",
            "input.dry-run",
        ] {
            assert!(text.contains(expected), "{} in {}", expected, text);
        }
        assert!(
            host.sent_paths().contains(
                &"GET /repos/acme/app/contents/.github/workflows/release.yml?ref=main".to_string()
            ),
            "{:?}",
            host.sent_paths()
        );
        let start = action_named(&node, "dispatch.run");
        assert_eq!(
            start["confirm"],
            "Start Release on the branch or tag above?"
        );
        host.answer(
            "POST",
            "/repos/acme/app/actions/workflows/12/dispatches",
            204,
            Value::Null,
        );
        let started = act(&host, "dispatch", "dispatch.run", start["params"].clone(), json!({
            "ref": "main", "input.version": "2.4.0", "input.channel": "beta", "input.dry-run": false
        })).unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/actions/workflows/12/dispatches")
                .unwrap(),
            json!({
                "ref": "main", "inputs": { "version": "2.4.0", "channel": "beta", "dry-run": "false" }
            })
        );
        assert_eq!(
            started.message.unwrap().text,
            "Started Release on main. It shows here once GitHub queues it."
        );
        assert_eq!(started.navigate.unwrap().page, "actions");
    }

    #[test]
    fn a_workflow_without_workflow_dispatch_says_so() {
        let host = connected();
        host.answer_text(
            "GET",
            "/repos/acme/app/contents/.github/workflows/ci.yml",
            200,
            "on:\n  push:\n",
        );
        let text = shown(&render(&host, "dispatch", json!({ "workflow": "11" })).unwrap());
        assert!(
            text.contains(
                "CI can't be started by hand: its file has no workflow_dispatch trigger."
            ),
            "{}",
            text
        );
    }
}
