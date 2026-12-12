//! Pipelines: the project's newest, a failed one retried; one beside the list with each job's state, a failed job
//! retried on its own; and a job's log, the lines where it failed found and shown first.
use crate::client::{GitLab, Project};
use crate::status_theme;
use crate::util::{fence, go_to, list, open, open_button, param, side, text};
use taskproxy_plugin_sdk::ui::{self, Action, Column, Node, TableRow};
use taskproxy_plugin_sdk::*;

/// The most lines of a log shown whole: its end, where a job fails.
const LINES_SHOWN: usize = 1000;
/// The most failing lines shown with the lines around them.
const MOST_FAILURES: usize = 30;
/// Lines shown before and after each failing line.
const AROUND: usize = 2;

/// The newest pipelines, each opened beside the list.
pub fn list_page(gl: &GitLab, project: &Project) -> Result<Node> {
    let found = gl.get(project.api("pipelines?per_page=25&order_by=id&sort=desc"))?;
    let rows: Vec<TableRow> = list(&found, "")
        .iter()
        .map(|p| {
            let id = p["id"].as_u64().unwrap_or(0);
            let status = p["status"].as_str().unwrap_or_default();
            let retry = if status == "failed" || status == "canceled" {
                ui::button(
                    Action::new("pipeline.retry", format!("Retry pipeline {id}")).param("id", id),
                    "warning",
                )
            } else {
                ui::muted("")
            };
            TableRow {
                cells: vec![
                    ui::badge(status, status_theme(status)),
                    open(p["web_url"].as_str().unwrap_or_default(), &format!("#{id}")),
                    ui::muted(p["ref"].as_str().unwrap_or_default()),
                    ui::muted(p["source"].as_str().unwrap_or_default()),
                    retry,
                ],
                action: Some(side(
                    format!("Open pipeline #{id}"),
                    "pipeline",
                    &[("id", &id.to_string())],
                )),
                theme: if status == "failed" {
                    String::from("danger")
                } else {
                    String::new()
                },
            }
        })
        .collect();
    if rows.is_empty() {
        return Ok(ui::empty("No pipelines yet in this project."));
    }
    Ok(Node::Table {
        columns: ["Status", "Pipeline", "Branch", "Started by", ""]
            .into_iter()
            .map(Column::from)
            .collect(),
        rows,
        angled: false,
    })
}

fn id_param(params: &Map<String, Value>, what: &str) -> Result<u64> {
    param(params, "id")
        .trim_start_matches('#')
        .parse()
        .map_err(|_| Error(format!("Which {what}?")))
}

/// A job's time, as `1m 5s`.
pub fn duration(seconds: Option<f64>) -> String {
    match seconds {
        Some(s) if s >= 60.0 => format!("{}m {}s", (s / 60.0) as u64, (s % 60.0) as u64),
        Some(s) => format!("{}s", s as u64),
        None => String::new(),
    }
}

/// A job that ended and can be run again.
fn retriable(status: &str) -> bool {
    matches!(status, "failed" | "canceled")
}

fn retry_job(id: &str, name: &str) -> Node {
    ui::button(
        Action::new("job.retry", format!("Retry {name}"))
            .icon("refresh")
            .param("id", id),
        "warning",
    )
}

/// One pipeline: each job's stage and state, failed ones first, each opening its log.
pub fn page(gl: &GitLab, project: &Project, params: &Map<String, Value>) -> Result<Node> {
    let id = id_param(params, "pipeline")?;
    let pipeline = gl.get(project.api(&format!("pipelines/{id}")))?;
    let found = gl.get(project.api(&format!("pipelines/{id}/jobs?per_page=100")))?;
    let status = text(&pipeline, "/status");
    let mut jobs: Vec<&Value> = list(&found, "").iter().collect();
    jobs.sort_by_key(|job| {
        (
            !(job["status"] == "failed" && job["allow_failure"] != true),
            job["id"].as_u64().unwrap_or(0),
        )
    });
    let mut toolbar: Vec<Node> = open_button(&text(&pipeline, "/web_url"))
        .into_iter()
        .collect();
    toolbar.push(ui::button(
        Action::new("pipeline.refresh", "Refresh").icon("refresh"),
        "",
    ));
    if retriable(&status) {
        toolbar.push(ui::button(
            Action::new("pipeline.retry", "Retry the failed jobs").param("id", id),
            "warning",
        ));
    }
    let rows: Vec<TableRow> = jobs
        .iter()
        .map(|job| {
            let job_id = text(job, "/id");
            let job_status = text(job, "/status");
            let name = text(job, "/name");
            let mut state = vec![ui::badge(job_status.clone(), status_theme(&job_status))];
            if job["allow_failure"] == true && job_status == "failed" {
                state.push(ui::muted("allowed to fail"));
            }
            TableRow {
                cells: vec![
                    ui::muted(text(job, "/stage")),
                    ui::text(name.clone()),
                    ui::row(state),
                    ui::muted(duration(job["duration"].as_f64())),
                    if retriable(&job_status) {
                        retry_job(&job_id, &name)
                    } else {
                        ui::muted("")
                    },
                ],
                action: Some(go_to(
                    format!("Open the log of {name}"),
                    "job",
                    &[("id", &job_id)],
                )),
                theme: if job_status == "failed" && job["allow_failure"] != true {
                    String::from("danger")
                } else {
                    String::new()
                },
            }
        })
        .collect();
    let mut children = vec![
        ui::row(vec![
            ui::badge(status.clone(), status_theme(&status)),
            ui::heading(format!("Pipeline #{id}"), 2),
        ]),
        ui::muted(format!(
            "On {}, commit {}.",
            text(&pipeline, "/ref"),
            text(&pipeline, "/sha").chars().take(8).collect::<String>()
        )),
        ui::toolbar(toolbar),
    ];
    if rows.is_empty() {
        children.push(ui::empty("This pipeline has no jobs."));
    } else {
        children.push(Node::Table {
            columns: ["Stage", "Job", "State", "Took", ""]
                .into_iter()
                .map(Column::from)
                .collect(),
            rows,
            angled: false,
        });
    }
    Ok(ui::stack(children))
}

/// Text without terminal colour codes, such as `\u{1b}[36;1m`.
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

/// A log line as shown: without colours, only what was left after its last carriage return (as a terminal shows a
/// progress line), and without GitLab's section markers. `None` for a line that only ends a section.
pub fn clean(line: &str) -> Option<String> {
    let plain = without_colors(line.trim_end_matches(['\r', '\n']));
    let shown = plain.rsplit('\r').next().unwrap_or("").to_string();
    if shown.is_empty() && plain.starts_with("section_") {
        return None;
    }
    Some(shown)
}

/// The log's lines as shown, each with its number in the log, from 1.
pub fn lines(log: &str) -> Vec<(usize, String)> {
    log.split('\n')
        .enumerate()
        .filter_map(|(index, line)| clean(line).map(|text| (index + 1, text)))
        .collect()
}

/// The most letters read after a failing word as the rest of that word, as `ures` after `fail`.
const WORD_ENDING: usize = 16;

/// Whether the word at `at` in the lowercased line is a count of none, as `0 failed` or `errors: 0`.
fn counted_none(lower: &str, at: usize, word: &str) -> bool {
    let before = lower[..at].trim_end();
    let zero_before = before
        .strip_suffix('0')
        .is_some_and(|rest| !rest.ends_with(|c: char| c.is_ascii_digit()));
    // (The rest of the word, as `ed` or `ures`: a few letters, so a line of letters without end isn't read to its
    // end from each word found in it)
    let rest = &lower[at + word.len()..];
    let mut ending = rest.len();
    for (count, (index, c)) in rest.char_indices().enumerate() {
        if count == WORD_ENDING || !c.is_alphabetic() {
            ending = index;
            break;
        }
    }
    let after = rest[ending..].trim_start_matches([':', '=', ' ']);
    let zero_after = after
        .strip_prefix('0')
        .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()));
    zero_before || zero_after
}

/// Whether a log line says something failed: an error, a failure, a panic, an exit code. A count of none, as
/// `0 failed`, isn't one.
pub fn fails(line: &str) -> bool {
    let lower = line.to_lowercase();
    [
        "error",
        "fail",
        "fatal",
        "panicked",
        "exception",
        "traceback",
        "exit code",
        "exit status",
    ]
    .iter()
    .any(|word| {
        lower
            .match_indices(word)
            .any(|(at, _)| !counted_none(&lower, at, word))
    })
}

/// The lines around each failing line, as runs of lines next to each other, in the log's order.
pub fn failures(lines: &[(usize, String)]) -> Vec<Vec<&(usize, String)>> {
    let found: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, (_, text))| fails(text))
        .map(|(index, _)| index)
        .take(MOST_FAILURES)
        .collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for index in found {
        let (start, end) = (
            index.saturating_sub(AROUND),
            (index + AROUND).min(lines.len() - 1),
        );
        match runs.last_mut() {
            Some(last) if start <= last.1 + 1 => last.1 = end,
            _ => runs.push((start, end)),
        }
    }
    runs.into_iter()
        .map(|(start, end)| lines[start..=end].iter().collect())
        .collect()
}

/// Lines with their numbers, in a code block.
fn numbered<'a>(lines: impl IntoIterator<Item = &'a (usize, String)>) -> String {
    lines
        .into_iter()
        .map(|(n, text)| format!("{n:>5} │ {text}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A job's log: where it failed first, then the end of the whole log.
pub fn job_page(gl: &GitLab, project: &Project, params: &Map<String, Value>) -> Result<Node> {
    let id = id_param(params, "job")?;
    let job = gl.get(project.api(&format!("jobs/{id}")))?;
    let log = gl.get_text(project.api(&format!("jobs/{id}/trace")))?;
    let status = text(&job, "/status");
    let name = text(&job, "/name");
    let pipeline = text(&job, "/pipeline/id");
    let mut toolbar: Vec<Node> = open_button(&text(&job, "/web_url")).into_iter().collect();
    toolbar.push(ui::button(
        Action::new("job.refresh", "Refresh").icon("refresh"),
        "",
    ));
    if retriable(&status) {
        toolbar.push(retry_job(&id.to_string(), &name));
    }
    if !pipeline.is_empty() {
        toolbar.push(ui::link(
            format!("Pipeline #{pipeline}"),
            go_to(
                format!("Open pipeline #{pipeline}"),
                "pipeline",
                &[("id", &pipeline)],
            ),
        ));
    }
    let mut children = vec![
        ui::row(vec![
            ui::badge(status.clone(), status_theme(&status)),
            ui::heading(format!("{name} (job {id})"), 2),
        ]),
        ui::muted(format!(
            "Stage {}, on {}, took {}.",
            text(&job, "/stage"),
            text(&job, "/ref"),
            duration(job["duration"].as_f64())
        )),
        ui::toolbar(toolbar),
    ];
    let lines = lines(&log);
    if lines.iter().all(|(_, text)| text.trim().is_empty()) {
        children.push(ui::empty("This job has no log yet."));
        return Ok(ui::stack(children));
    }
    let runs = failures(&lines);
    if status == "failed" || !runs.is_empty() {
        let found: Vec<Node> = if runs.is_empty() {
            vec![ui::muted(
                "No line says what failed. Read the end of the log below.",
            )]
        } else {
            runs.into_iter()
                .map(|run| ui::markdown(fence(&numbered(run), "")))
                .collect()
        };
        children.push(Node::Section {
            key: String::from("job-failed"),
            title: String::from("Where it failed"),
            subtitle: None,
            open: status == "failed",
            children: found,
        });
    }
    let shown = lines.len().saturating_sub(LINES_SHOWN);
    let mut whole = Vec::new();
    if shown > 0 {
        whole.push(ui::muted(format!(
            "The last {LINES_SHOWN} of {} lines. Open the job on GitLab for all of them.",
            lines.len()
        )));
    }
    whole.push(ui::markdown(fence(&numbered(&lines[shown..]), "")));
    children.push(Node::Section {
        key: String::from("job-log"),
        title: String::from("Log"),
        subtitle: None,
        open: status != "failed",
        children: whole,
    });
    Ok(ui::stack(children))
}

/// Answers the pipeline and job actions; `None` for another.
pub fn action(
    gl: &GitLab,
    project: &Project,
    request: &ActionRequest,
) -> Result<Option<ActionResult>> {
    let p = &request.params;
    Ok(Some(match request.action.as_str() {
        "pipeline.refresh" | "job.refresh" => ActionResult::refresh(),
        "pipeline.retry" => {
            let id = id_param(p, "pipeline")?;
            gl.post(project.api(&format!("pipelines/{id}/retry")), &json!({}))?;
            ActionResult::refresh().with_message(format!("Pipeline {id} is running again."), "info")
        }
        "job.retry" => {
            let id = id_param(p, "job")?;
            let made = gl.post(project.api(&format!("jobs/{id}/retry")), &json!({}))?;
            let again = text(&made, "/id");
            // (On its log, the new run's log; elsewhere, the page again with the job running)
            if request.page == "job" && !again.is_empty() {
                let mut to = Map::new();
                to.insert(String::from("id"), json!(again));
                ActionResult::navigate("job", to).with_message(
                    format!("Job {id} is running again, as job {again}."),
                    "info",
                )
            } else {
                ActionResult::refresh().with_message(format!("Job {id} is running again."), "info")
            }
        }
        _ => return Ok(None),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GitLabPlugin;
    use crate::testing::FakeHost;

    const TRACE: &str = "\u{1b}[0KRunning with gitlab-runner\n\
section_start:1700000000:step_script\r\u{1b}[0K\u{1b}[0K\u{1b}[36;1mExecuting \"step_script\" stage\u{1b}[0;m\n\
$ cargo test\n\
Compiling shop\n\
running 4 tests\n\
test login::works ... ok\n\
test login::times_out ... FAILED\n\
\n\
thread 'login::times_out' panicked at src/login.rs:40:5\n\
test result: FAILED. 3 passed; 1 failed; 0 ignored\n\
section_end:1700000100:step_script\r\u{1b}[0K\n\
\u{1b}[31;1mERROR: Job failed: exit code 101\n\
\u{1b}[0;m\n";

    #[test]
    fn logs_lose_colours_progress_and_section_markers() {
        assert_eq!(clean("\u{1b}[32;1mok\u{1b}[0;m"), Some(String::from("ok")));
        assert_eq!(
            clean("Downloading 10%\rDownloading 100%\r"),
            Some(String::from("Downloading 100%"))
        );
        assert_eq!(
            clean("section_start:1:build\r\u{1b}[0KBuilding"),
            Some(String::from("Building"))
        );
        assert_eq!(clean("section_end:1:build\r\u{1b}[0K"), None);
        let shown = lines(TRACE);
        assert_eq!(
            shown[1],
            (2, String::from("Executing \"step_script\" stage"))
        );
        assert!(
            shown.iter().all(|(_, text)| !text.starts_with("section_")),
            "{shown:?}"
        );
    }

    /// Failing lines are found, a count of none isn't one, and each comes with the lines around it.
    #[test]
    fn the_lines_where_a_job_failed_are_found() {
        assert!(fails("test login::times_out ... FAILED"));
        assert!(fails("ERROR: Job failed: exit code 1"));
        assert!(fails("thread 'main' panicked at src/main.rs:2:5"));
        assert!(fails("test result: FAILED. 3 passed; 1 failed"));
        assert!(!fails("test result: ok. 4 passed; 0 failed; 0 ignored"));
        assert!(!fails("Errors: 0, Warnings: 2"));
        assert!(fails("10 failed"), "ten isn't none");
        assert!(!fails("Compiling shop"));
        let shown = lines(TRACE);
        let runs = failures(&shown);
        let first: Vec<&str> = runs[0].iter().map(|(_, text)| text.as_str()).collect();
        assert!(
            first.contains(&"test login::works ... ok")
                && first.contains(&"test login::times_out ... FAILED"),
            "{first:?}"
        );
        assert!(
            runs.iter()
                .flatten()
                .any(|(_, text)| text == "ERROR: Job failed: exit code 101"),
            "{runs:?}"
        );
    }

    /// A line of failing words run together, megabytes of it, is read once, not once from each word in it.
    #[test]
    fn a_line_of_failing_words_without_end_is_read_once() {
        let line = format!("{}: 0", "error".repeat(400_000));
        assert!(fails(&line));
        assert!(!fails("failures: 0"), "a word's own ending is still read");
        assert!(!fails("0 errors"));
    }

    /// A pipeline lists its jobs, the failed one first with Retry; its log shows where it failed before the rest,
    /// and Retry runs that job again.
    #[test]
    fn a_pipelines_failed_job_shows_its_failure_first_and_is_retried() {
        let host = FakeHost::connected();
        host.answer("GET", "pipelines/70", 200, json!({ "id": 70, "status": "failed", "ref": "main", "sha": "0123456789", "web_url": "https://gitlab.com/acme/shop/-/pipelines/70" }));
        host.answer("GET", "pipelines/70/jobs", 200, json!([
            { "id": 302, "name": "lint", "stage": "test", "status": "success", "duration": 12.5 },
            { "id": 301, "name": "unit", "stage": "test", "status": "failed", "duration": 65.0 },
        ]));
        let render = |page: &str, id: &str| {
            serde_json::to_string(
                &GitLabPlugin
                    .render(
                        &host,
                        RenderRequest {
                            page: page.to_string(),
                            params: json!({ "id": id }).as_object().unwrap().clone(),
                        },
                    )
                    .unwrap(),
            )
            .unwrap()
        };
        let page = render("pipeline", "70");
        assert!(
            page.find("unit").unwrap() < page.find("lint").unwrap(),
            "failed first: {page}"
        );
        assert!(
            page.contains("Retry unit") && !page.contains("Retry lint") && page.contains("1m 5s"),
            "{page}"
        );
        host.answer("GET", "jobs/301", 200, json!({ "id": 301, "name": "unit", "stage": "test", "status": "failed", "ref": "main", "pipeline": { "id": 70 } }));
        host.answer("GET", "jobs/301/trace", 200, json!(TRACE));
        let page = render("job", "301");
        let (failed, log) = (
            page.find("Where it failed").unwrap(),
            page.find("\"title\":\"Log\"").unwrap(),
        );
        assert!(
            failed < log && page[failed..log].contains("panicked at src/login.rs"),
            "{page}"
        );
        host.answer("POST", "jobs/301/retry", 201, json!({ "id": 305 }));
        let retried = GitLabPlugin
            .action(
                &host,
                ActionRequest {
                    page: String::from("job"),
                    action: String::from("job.retry"),
                    params: json!({ "id": "301" }).as_object().unwrap().clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            host.sent
                .borrow()
                .last()
                .unwrap()
                .url
                .ends_with("/jobs/301/retry")
        );
        assert_eq!(
            retried.navigate.unwrap().params["id"],
            "305",
            "the new run's log opens"
        );
        let retried = GitLabPlugin
            .action(
                &host,
                ActionRequest {
                    page: String::from("pipeline"),
                    action: String::from("job.retry"),
                    params: json!({ "id": 301 }).as_object().unwrap().clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(retried.refresh);
    }
}
