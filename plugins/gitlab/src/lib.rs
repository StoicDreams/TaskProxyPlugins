//! GitLab for Task Proxy: the project's issues, filtered by labels, milestone and state, each opened beside the list
//! with its comments and images, edited in place, and new ones made for the branch checked out (and, for Task Proxy's
//! commits, the tickets they're linked to as `#12`, with a note once a commit is pushed, closed if asked); its merge
//! requests, with their changes and threads beside the lines, comments, merging once the pipeline passed, a title and
//! description drafted by AI, and those waiting on your review approved in place (and opening one from Git Across
//! Repos); and its pipelines, each job's state, a failed job's log with where it failed first, and retrying a job or a
//! pipeline. The project comes from the project's git remotes on gitlab.com, or on the GitLab of your own named in the
//! Server setting; the personal access token is the plugin's other setting.
mod client;
mod images;
mod issues;
mod merge_requests;
mod pipelines;
mod util;

use client::{GitLab, Project, encode};
use taskproxy_plugin_sdk::ui::{self, Action, Node};
use taskproxy_plugin_sdk::*;
use util::{open, param};

pub struct GitLabPlugin;

/// The most issues, merge requests or pipelines listed.
pub(crate) const MOST: usize = 50;

/// The pages the manifest lists, which `go` and `side` open.
pub const PAGES: &[&str] = &[
    "issues",
    "new-issue",
    "merge-requests",
    "pipelines",
    "issue",
    "merge-request",
    "pipeline",
    "job",
];

fn settings_button() -> Node {
    ui::button(
        Action::host("Open GitLab settings", HostAction::OpenSettings).icon("gear"),
        "primary",
    )
}

/// Shown on every page until the token is set.
fn setup() -> Node {
    ui::stack(vec![
        ui::notice(
            "GitLab needs a personal access token before it can connect.",
            "info",
        ),
        ui::markdown(
            "1. On GitLab, open **Preferences**, **Access tokens**, and add one with the **api** scope.\n2. In the plugin's settings, enter it, and for a GitLab of your own (not gitlab.com) its address as the **Server**.\n\nThe project comes from this project's git remotes on that server. The token is saved encrypted with your other Task Proxy secrets, only this plugin can read it, and it's only sent to that server.",
        ),
        ui::toolbar(vec![settings_button()]),
    ])
}

/// The address for the project's open issues: yours (or `everyone`'s) holding `search`, newest change first.
pub fn issues_query(project: &Project, search: &str, everyone: bool) -> String {
    let scope = if everyone { "all" } else { "assigned_to_me" };
    let mut url = project.api(&format!(
        "issues?state=opened&scope={scope}&order_by=updated_at&per_page={MOST}"
    ));
    let search = search.trim().trim_start_matches('#');
    if let Ok(iid) = search.parse::<u64>() {
        url.push_str(&format!("&iids[]={iid}"));
    } else if !search.is_empty() {
        url.push_str(&format!("&search={}", encode(search)));
    }
    url
}

/// An open issue: its iid, title, web address and labels.
type Issue = (u64, String, String, Vec<String>);

/// The open issues a query finds.
fn issues(gl: &GitLab, url: String) -> Result<Vec<Issue>> {
    Ok(gl
        .get(url)?
        .as_array()
        .into_iter()
        .flatten()
        .take(MOST)
        .filter_map(|i| {
            let labels = i["labels"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
            Some((
                i["iid"].as_u64()?,
                i["title"].as_str().unwrap_or_default().to_string(),
                i["web_url"].as_str().unwrap_or_default().to_string(),
                labels,
            ))
        })
        .collect())
}

/// A pipeline's status as a badge's theme.
pub fn status_theme(status: &str) -> &'static str {
    match status {
        "success" => "success",
        "failed" => "danger",
        "canceled" | "skipped" | "manual" => "warning",
        _ => "info",
    }
}

/// The note on an issue about a pushed commit: its short id (linked when its address is known), branch and message.
pub fn commit_note(request: &TicketCommitRequest) -> String {
    let short: String = request.commit.chars().take(7).collect();
    let id = match &request.url {
        Some(url) if !url.is_empty() => format!("[`{short}`]({url})"),
        _ => format!("`{short}`"),
    };
    let branch = if request.branch.is_empty() {
        String::new()
    } else {
        format!(" on `{}`", request.branch)
    };
    format!(
        "Commit {id}{branch}:\n\n{}",
        as_text(request.message.trim())
    )
}

/// Links that open a page: `go` in place, `side` beside the current one, as an issue beside its list. The page is
/// `to`, and the other params are its own.
fn go(request: &ActionRequest) -> Result<Option<ActionResult>> {
    if request.action != "go" && request.action != "side" {
        return Ok(None);
    }
    let to = param(&request.params, "to");
    if !PAGES.contains(&to.as_str()) {
        return Err(Error(format!("GitLab has no page named {to}.")));
    }
    let mut params = request.params.clone();
    params.remove("to");
    let result = ActionResult::navigate(to, params);
    Ok(Some(if request.action == "side" {
        result.beside()
    } else {
        result
    }))
}

/// Text for a note that GitLab reads only as text: a line starting with `/` would otherwise be run as a quick action
/// (a commit message's `/close the old path` closing the issue), so its slash is escaped, which markdown shows as `/`.
pub fn as_text(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            let start = line.len() - line.trim_start().len();
            if line[start..].starts_with('/') {
                format!("{}\\{}", &line[..start], &line[start..])
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// An issue's iid from a ticket's key (`12`, or `#12`).
fn issue_iid(key: &str) -> Result<u64> {
    key.trim_start_matches('#')
        .parse()
        .map_err(|_| Error(format!("{key} isn't an issue's number.")))
}

/// The project a folder of the open project names in its remotes, for opening a merge request there.
fn project_of(host: &dyn Host, folder: &str) -> Result<Project> {
    host.git_remotes()?
        .into_iter()
        .find(|r| r.repo == folder)
        .and_then(|r| {
            r.remotes
                .iter()
                .filter(|m| m.name == "origin")
                .chain(r.remotes.iter())
                .find_map(|m| Project::parse(&m.url))
        })
        .ok_or_else(|| {
            Error(format!(
                "This repo's remotes aren't on {}.",
                client::server().trim_start_matches("https://")
            ))
        })
}

/// The card under the Git Controller's branch picker: the branch's newest merge request, its state and pipeline.
fn branch_card(gl: &GitLab, project: &Project, branch: &str) -> Result<Option<Node>> {
    let found = gl.get(project.api(&format!(
        "merge_requests?source_branch={}&state=all&order_by=updated_at&per_page=1",
        encode(branch)
    )))?;
    let Some(listed) = found.as_array().and_then(|v| v.first()) else {
        return Ok(None);
    };
    let iid = listed["iid"].as_u64().unwrap_or(0);
    // (Its pipeline is only in the merge request's own answer, not the list's)
    let mr = &gl
        .get(project.api(&format!("merge_requests/{iid}")))
        .unwrap_or_else(|_| listed.clone());
    let (state, theme) = match (
        mr["state"].as_str().unwrap_or_default(),
        mr["draft"] == true,
    ) {
        ("merged", _) => ("Merged", "primary"),
        ("closed", _) => ("Closed", "secondary"),
        (_, true) => ("Draft", "secondary"),
        _ => ("Open", "success"),
    };
    let mut row = vec![
        ui::badge(state, theme),
        open(
            mr["web_url"].as_str().unwrap_or_default(),
            &format!("!{iid} {}", mr["title"].as_str().unwrap_or_default()),
        ),
    ];
    if let Some(pipeline) = mr["head_pipeline"]["status"]
        .as_str()
        .or_else(|| mr["pipeline"]["status"].as_str())
    {
        row.push(ui::badge(
            format!("Pipeline {pipeline}"),
            status_theme(pipeline),
        ));
    }
    Ok(Some(ui::row(row)))
}

impl Plugin for GitLabPlugin {
    fn branch_info(&self, host: &dyn Host, request: BranchInfoRequest) -> Result<Option<Node>> {
        let Some(gl) = GitLab::connect(host)? else {
            return Ok(None);
        };
        let Ok(project) = gl.project() else {
            return Ok(None);
        };
        branch_card(&gl, &project, &request.branch)
    }

    fn render(&self, host: &dyn Host, request: RenderRequest) -> Result<Node> {
        let Some(gl) = GitLab::connect(host)? else {
            return Ok(setup());
        };
        let project = match gl.project() {
            Ok(project) => project,
            Err(err) => return Ok(ui::notice(err.0, "info")),
        };
        let p = &request.params;
        let page = match request.page.as_str() {
            "issues" => issues::list_page(&gl, &project, p),
            "new-issue" => issues::new_page(&gl, &project, p),
            "issue" => issues::page(&gl, &project, p),
            "merge-requests" => merge_requests::list_page(&gl, &project),
            "merge-request" => merge_requests::page(&gl, &project, p),
            "pipelines" => pipelines::list_page(&gl, &project),
            "pipeline" => pipelines::page(&gl, &project, p),
            "job" => pipelines::job_page(&gl, &project, p),
            other => return Err(Error(format!("GitLab has no page named {other}."))),
        };
        page.or_else(|err| {
            if err.0.contains("token") {
                Ok(ui::stack(vec![
                    ui::notice(err.0, "warning"),
                    ui::toolbar(vec![settings_button()]),
                ]))
            } else {
                Err(err)
            }
        })
    }

    fn action(&self, host: &dyn Host, request: ActionRequest) -> Result<ActionResult> {
        if let Some(result) = go(&request)? {
            return Ok(result);
        }
        let gl = GitLab::connect(host)?
            .ok_or_else(|| Error::new("Enter the GitLab token in the plugin's settings first."))?;
        let project = gl.project()?;
        let handled = match request.action.split('.').next().unwrap_or("") {
            "issues" | "issue" => issues::action(&gl, &project, &request)?,
            "mr" => merge_requests::action(&gl, &project, &request)?,
            "pipeline" | "job" => pipelines::action(&gl, &project, &request)?,
            _ => None,
        };
        handled.ok_or_else(|| {
            Error(format!(
                "GitLab does not know the action {}.",
                request.action
            ))
        })
    }

    fn tickets(&self, host: &dyn Host, request: TicketsRequest) -> Result<Vec<Ticket>> {
        let Some(gl) = GitLab::connect(host)? else {
            return Ok(Vec::new());
        };
        let project = gl.project()?;
        Ok(issues(
            &gl,
            issues_query(&project, &request.search, request.everyone),
        )?
        .into_iter()
        .map(|(iid, title, url, _)| Ticket {
            key: iid.to_string(),
            title,
            url,
            reference: format!("#{iid}"),
        })
        .collect())
    }

    fn ticket_commit(&self, host: &dyn Host, request: TicketCommitRequest) -> Result<()> {
        let gl = GitLab::connect(host)?
            .ok_or_else(|| Error::new("Enter the GitLab token in the plugin's settings first."))?;
        // (The commit's own repo's project, not whichever is selected now)
        let project = project_of(host, &request.repo).or_else(|_| gl.project())?;
        let iid = issue_iid(&request.key)?;
        gl.post(
            project.api(&format!("issues/{iid}/notes")),
            &json!({ "body": commit_note(&request) }),
        )?;
        if request.move_to.as_deref() == Some("close") {
            gl.put(
                project.api(&format!("issues/{iid}")),
                &json!({ "state_event": "close" }),
            )?;
        }
        Ok(())
    }

    /// A comment from one of Task Proxy's agents, as the user let it: a note shown as text, never run as quick actions.
    fn ticket_comment(&self, host: &dyn Host, request: TicketCommentRequest) -> Result<()> {
        let gl = GitLab::connect(host)?
            .ok_or_else(|| Error::new("Enter the GitLab token in the plugin's settings first."))?;
        let project = gl.project()?;
        let iid = issue_iid(&request.key)?;
        if request.text.trim().is_empty() {
            return Err(Error::new("The comment is empty."));
        }
        gl.post(
            project.api(&format!("issues/{iid}/notes")),
            &json!({ "body": as_text(request.text.trim()) }),
        )?;
        Ok(())
    }

    /// Time spent on an issue, added to its spent time (`/spend`'s), with what was done as a note.
    fn ticket_time(&self, host: &dyn Host, request: TicketTimeRequest) -> Result<()> {
        let gl = GitLab::connect(host)?
            .ok_or_else(|| Error::new("Enter the GitLab token in the plugin's settings first."))?;
        let project = gl.project()?;
        let iid = issue_iid(&request.key)?;
        let minutes = (request.seconds / 60).max(1);
        gl.post(
            project.api(&format!("issues/{iid}/add_spent_time?duration={minutes}m")),
            &json!({}),
        )?;
        if !request.comment.trim().is_empty() {
            gl.post(project.api(&format!("issues/{iid}/notes")), &json!({ "body": format!("Spent {minutes}m: {}", as_text(request.comment.trim())) }))?;
        }
        Ok(())
    }

    /// An open issue can be closed once its commit is pushed.
    fn ticket_moves(
        &self,
        host: &dyn Host,
        _request: TicketMovesRequest,
    ) -> Result<Vec<TicketMove>> {
        Ok(match GitLab::connect(host)? {
            Some(_) => vec![TicketMove {
                id: String::from("close"),
                name: String::from("Closed"),
            }],
            None => Vec::new(),
        })
    }

    fn open_pull(&self, host: &dyn Host, request: OpenPullRequest) -> Result<OpenedPull> {
        let gl = GitLab::connect(host)?
            .ok_or_else(|| Error::new("Enter the GitLab token in the plugin's settings first."))?;
        let project = project_of(host, &request.repo)?;
        if request.base.as_deref().map(str::trim) == Some(request.branch.as_str()) {
            return Err(Error(format!(
                "{} is the branch it would merge into.",
                request.branch
            )));
        }
        // (One already open for the branch is answered, not opened again)
        let open_now = gl.get(project.api(&format!(
            "merge_requests?state=opened&source_branch={}",
            encode(&request.branch)
        )))?;
        if let Some(mr) = open_now.as_array().and_then(|v| v.first()) {
            return Ok(OpenedPull {
                number: mr["iid"].as_u64().unwrap_or(0).to_string(),
                title: mr["title"].as_str().unwrap_or_default().to_string(),
                url: mr["web_url"].as_str().unwrap_or_default().to_string(),
                existing: true,
            });
        }
        let target = match request
            .base
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            Some(base) => base.to_string(),
            None => gl.get(project.api(""))?["default_branch"]
                .as_str()
                .unwrap_or("main")
                .to_string(),
        };
        if target == request.branch {
            return Err(Error(format!(
                "{} is the branch it would merge into.",
                request.branch
            )));
        }
        let title = if request.title.trim().is_empty() {
            request.branch.clone()
        } else {
            request.title.trim().to_string()
        };
        let title = if request.draft {
            format!("Draft: {title}")
        } else {
            title
        };
        let made = gl.post(project.api("merge_requests"), &json!({ "source_branch": request.branch, "target_branch": target, "title": title, "description": request.body }))?;
        Ok(OpenedPull {
            number: made["iid"].as_u64().unwrap_or(0).to_string(),
            title,
            url: made["web_url"].as_str().unwrap_or_default().to_string(),
            existing: false,
        })
    }

    fn create_release(
        &self,
        host: &dyn Host,
        request: CreateReleaseRequest,
    ) -> Result<CreatedRelease> {
        let gl = GitLab::connect(host)?
            .ok_or_else(|| Error::new("Enter the GitLab token in the plugin's settings first."))?;
        let tag = request.tag.trim();
        if tag.is_empty() || tag.contains(char::is_whitespace) || tag.contains("..") {
            return Err(Error::new("Name the release's tag, such as v2.4.0."));
        }
        if request.draft {
            return Err(Error::new(
                "GitLab has no draft releases: a release there is published as it's made. Make it without the draft choice.",
            ));
        }
        let project = project_of(host, &request.repo)?;
        // (A tag the repository doesn't have yet is made at the branch named, else the default one)
        let at = match request
            .target
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            Some(target) => target.to_string(),
            None => gl.get(project.api(""))?["default_branch"]
                .as_str()
                .unwrap_or("main")
                .to_string(),
        };
        let name = Some(request.name.trim())
            .filter(|n| !n.is_empty())
            .unwrap_or(tag);
        let made = gl.post(
            project.api("releases"),
            &json!({ "tag_name": tag, "name": name, "description": request.body, "ref": at }),
        )?;
        Ok(CreatedRelease {
            name: made["name"].as_str().unwrap_or(name).to_string(),
            tag: made["tag_name"].as_str().unwrap_or(tag).to_string(),
            url: made["_links"]["self"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            draft: false,
        })
    }
}

export_plugin!(GitLabPlugin);

/// A stand-in for Task Proxy, for tests, which never run as WebAssembly.
#[cfg(not(target_arch = "wasm32"))]
pub mod testing {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Answers HTTP requests from canned responses by method and the address without its query, and keeps what was
    /// sent, the plugin's storage, and what the AI was asked.
    #[derive(Default)]
    pub struct FakeHost {
        pub vars: HashMap<String, String>,
        pub answers: RefCell<HashMap<String, (u16, Value)>>,
        pub sent: RefCell<Vec<HttpRequest>>,
        pub remotes: Vec<GitRepo>,
        pub store: RefCell<HashMap<String, Value>>,
        /// The branch checked out.
        pub branch: RefCell<Option<String>>,
        /// The spec Task Proxy runs the plugin with; `None` answers with an error, as before spec 0.1.1.
        pub spec: Option<String>,
        /// What `ai_write` answers. `None` refuses, as when AI is off for plugins.
        pub ai: RefCell<Option<String>>,
        /// What `ai_write` was asked, as instructions and text.
        pub ai_asked: RefCell<Vec<(String, String)>>,
    }

    impl FakeHost {
        /// With a token, in a project whose own repo's origin is gitlab.com/acme/shop, on `main`.
        pub fn connected() -> Self {
            FakeHost {
                vars: HashMap::from([(client::TOKEN.to_string(), String::from("glpat"))]),
                remotes: vec![GitRepo {
                    repo: String::new(),
                    selected: true,
                    branch: Some(String::from("main")),
                    remotes: vec![GitRemote {
                        name: String::from("origin"),
                        url: String::from("git@gitlab.com:acme/shop.git"),
                    }],
                }],
                branch: RefCell::new(Some(String::from("main"))),
                spec: Some(String::from(SPEC_VERSION)),
                ..Default::default()
            }
        }

        /// The answer for a method and the address's path after `https://gitlab.com/api/v4/projects/acme%2Fshop/`
        /// (or after `https://gitlab.com/api/v4/` for others), such as `GET issues`. A string body is answered as
        /// that text, as a log or a base64 file is.
        pub fn answer(&self, method: &str, path: &str, status: u16, body: Value) {
            self.answers
                .borrow_mut()
                .insert(format!("{method} {path}"), (status, body));
        }

        /// The last request's body, as JSON.
        pub fn sent_body(&self) -> Value {
            self.sent
                .borrow()
                .last()
                .and_then(|r| r.body.as_deref())
                .map(|b| serde_json::from_str(b).unwrap())
                .unwrap_or(Value::Null)
        }
    }

    impl Host for FakeHost {
        fn var(&self, key: &str) -> Result<Option<String>> {
            Ok(self.vars.get(key).cloned())
        }
        fn store_get(&self, key: &str) -> Result<Option<Value>> {
            Ok(self.store.borrow().get(key).cloned())
        }
        fn store_set(&self, key: &str, value: Option<Value>) -> Result<()> {
            match value {
                Some(value) => self.store.borrow_mut().insert(key.to_string(), value),
                None => self.store.borrow_mut().remove(key),
            };
            Ok(())
        }
        fn project_file_read(&self, _path: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn project_file_write(&self, _path: &str, _text: &str) -> Result<()> {
            Ok(())
        }
        fn current_branch(&self) -> Result<Option<String>> {
            Ok(self.branch.borrow().clone())
        }
        fn now_ms(&self) -> Result<u64> {
            Ok(0)
        }
        fn host_info(&self) -> Result<HostInfo> {
            let spec = self
                .spec
                .clone()
                .ok_or_else(|| Error::new("This host does not report its details."))?;
            Ok(HostInfo {
                app: String::from("2.3.0"),
                spec,
                platform: String::from("linux"),
            })
        }
        fn git_remotes(&self) -> Result<Vec<GitRepo>> {
            Ok(self.remotes.clone())
        }
        fn ai_write(&self, instructions: &str, text: &str) -> Result<String> {
            self.ai_asked
                .borrow_mut()
                .push((instructions.to_string(), text.to_string()));
            self.ai
                .borrow()
                .clone()
                .ok_or_else(|| Error::new("AI is off for plugins."))
        }
        fn http(&self, request: &HttpRequest) -> Result<HttpResponse> {
            self.sent.borrow_mut().push(request.clone());
            let path = request
                .url
                .strip_prefix("https://gitlab.com/api/v4/projects/acme%2Fshop/")
                .or_else(|| request.url.strip_prefix("https://gitlab.com/api/v4/"))
                .unwrap_or(&request.url);
            let path = path.split('?').next().unwrap_or(path);
            let key = format!("{} {}", request.method, path);
            let (status, body) = self
                .answers
                .borrow()
                .get(&key)
                .cloned()
                .ok_or_else(|| Error(format!("No answer set for {key}")))?;
            let body = match body {
                Value::String(text) => text,
                other => other.to_string(),
            };
            Ok(HttpResponse { status, body })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeHost;
    use super::*;

    /// The manifest names the plugin's pages, settings and what it adds to Task Proxy as the code has them.
    #[test]
    fn the_manifest_matches_the_plugin() {
        let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        assert_eq!(manifest["id"], "gitlab");
        assert_eq!(manifest["apiVersion"], API_VERSION);
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        let mut listed: Vec<&str> = manifest["pages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|page| page["id"].as_str().unwrap())
            .collect();
        listed.sort();
        let mut pages = PAGES.to_vec();
        pages.sort();
        assert_eq!(listed, pages);
        let variables = manifest["permissions"]["variables"].as_array().unwrap();
        let keys: Vec<&str> = variables
            .iter()
            .map(|variable| variable["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, vec![client::TOKEN, client::SERVER_SETTING]);
        assert_eq!(variables[0]["secret"], true);
        assert_eq!(variables[1]["server"], true);
        assert!(variables[1].get("secret").is_none());
        assert_eq!(manifest["permissions"]["hosts"], json!(["gitlab.com"]));
        assert_eq!(
            manifest["permissions"]["git"],
            json!(["currentBranch", "remotes"])
        );
        assert_eq!(manifest["permissions"]["ai"], json!(["write"]));
        assert_eq!(
            manifest["contributes"],
            json!(["tickets", "pullRequests", "gitBranchInfo", "releases"])
        );
    }

    #[test]
    fn issues_are_asked_for_by_whose_and_what() {
        let project = Project {
            path: String::from("acme/shop"),
        };
        let mine = issues_query(&project, "", false);
        assert!(
            mine.contains("scope=assigned_to_me")
                && mine.contains("state=opened")
                && !mine.contains("search="),
            "{mine}"
        );
        assert!(
            issues_query(&project, "login bug", true).contains("scope=all")
                && issues_query(&project, "login bug", true).ends_with("&search=login%20bug")
        );
        assert!(issues_query(&project, "#12", false).ends_with("&iids[]=12"));
    }

    /// Your issues are tickets named `#12`; a pushed commit gets a note, and the issue closes when that was chosen.
    #[test]
    fn an_agents_comment_is_a_note_that_runs_nothing() {
        let host = FakeHost::connected();
        host.answer("POST", "issues/12/notes", 201, json!({ "id": 1 }));
        GitLabPlugin
            .ticket_comment(
                &host,
                TicketCommentRequest {
                    key: String::from("#12"),
                    text: String::from("Looks done.\n/close"),
                },
            )
            .unwrap();
        let body: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(body["body"], "Looks done.\n\\/close");
    }

    #[test]
    fn notes_never_run_quick_actions() {
        assert_eq!(
            as_text("Move files\n/close the old path\n  /assign me\nkeep a/b"),
            "Move files\n\\/close the old path\n  \\/assign me\nkeep a/b"
        );
        let request = TicketCommitRequest {
            commit: String::from("0123456789"),
            message: String::from("/close\nDone"),
            ..Default::default()
        };
        assert!(
            commit_note(&request).ends_with("\\/close\nDone"),
            "{}",
            commit_note(&request)
        );
    }

    #[test]
    fn issues_are_tickets_noted_and_closed() {
        let host = FakeHost::connected();
        host.answer("GET", "issues", 200, json!([{ "iid": 12, "title": "Fix the login", "web_url": "https://gitlab.com/acme/shop/-/issues/12", "labels": ["bug"] }]));
        host.answer("POST", "issues/12/notes", 201, json!({ "id": 1 }));
        host.answer("PUT", "issues/12", 200, json!({ "iid": 12 }));
        let tickets = GitLabPlugin
            .tickets(
                &host,
                TicketsRequest {
                    search: String::from("login"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            (tickets[0].key.as_str(), tickets[0].reference.as_str()),
            ("12", "#12")
        );
        assert!(
            host.sent.borrow()[0]
                .headers
                .get("PRIVATE-TOKEN")
                .is_some_and(|t| t == "glpat")
        );
        assert_eq!(
            GitLabPlugin
                .ticket_moves(
                    &host,
                    TicketMovesRequest {
                        key: String::from("12")
                    }
                )
                .unwrap()[0]
                .id,
            "close"
        );
        let request = TicketCommitRequest {
            key: String::from("12"),
            branch: String::from("main"),
            commit: String::from("0123456789"),
            message: String::from("#12 Fix the login"),
            url: Some(String::from(
                "https://gitlab.com/acme/shop/-/commit/0123456789",
            )),
            move_to: Some(String::from("close")),
            ..Default::default()
        };
        GitLabPlugin.ticket_commit(&host, request.clone()).unwrap();
        let sent = host.sent.borrow();
        let note: Value =
            serde_json::from_str(sent[sent.len() - 2].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            note["body"],
            "Commit [`0123456`](https://gitlab.com/acme/shop/-/commit/0123456789) on `main`:\n\n#12 Fix the login"
        );
        let close: Value =
            serde_json::from_str(sent.last().unwrap().body.as_deref().unwrap()).unwrap();
        assert_eq!(close["state_event"], "close");
        drop(sent);
        // Time logged as spent time, with its note
        host.answer("POST", "issues/12/add_spent_time", 201, json!({}));
        GitLabPlugin
            .ticket_time(
                &host,
                TicketTimeRequest {
                    key: String::from("12"),
                    seconds: 5400,
                    started: 0,
                    lower_remaining: true,
                    comment: String::from("Login fix"),
                },
            )
            .unwrap();
        let sent = host.sent.borrow();
        assert!(
            sent[sent.len() - 2]
                .url
                .ends_with("issues/12/add_spent_time?duration=90m"),
            "{}",
            sent[sent.len() - 2].url
        );
        assert!(
            sent.last()
                .unwrap()
                .body
                .as_deref()
                .unwrap()
                .contains("Spent 90m: Login fix")
        );
    }

    /// A row opens its page beside the list, a link in place, and only one of the plugin's own pages.
    #[test]
    fn pages_open_beside_or_in_place_and_only_the_plugins_own() {
        let host = FakeHost::default();
        let ask = |action: &str, params: Value| ActionRequest {
            action: action.to_string(),
            params: params.as_object().unwrap().clone(),
            ..Default::default()
        };
        let beside = GitLabPlugin
            .action(&host, ask("side", json!({ "to": "issue", "iid": "12" })))
            .unwrap()
            .navigate
            .unwrap();
        assert!(
            beside.side
                && beside.page == "issue"
                && beside.params.get("to").is_none()
                && beside.params["iid"] == "12"
        );
        assert!(
            !GitLabPlugin
                .action(&host, ask("go", json!({ "to": "job", "id": "3" })))
                .unwrap()
                .navigate
                .unwrap()
                .side
        );
        assert!(
            GitLabPlugin
                .action(&host, ask("go", json!({ "to": "settings" })))
                .is_err()
        );
    }

    /// Merge requests waiting on your review come first, with Approve; a failed pipeline offers Retry.
    #[test]
    fn merge_requests_waiting_on_you_and_failed_pipelines_are_acted_on() {
        let host = FakeHost::connected();
        host.answer("GET", "user", 200, json!({ "id": 7 }));
        host.answer("GET", "merge_requests", 200, json!([
            { "iid": 1, "title": "Mine", "author": { "id": 7, "name": "Me" }, "reviewers": [{ "id": 7 }], "web_url": "u1", "source_branch": "a" },
            { "iid": 2, "title": "Theirs", "author": { "id": 8, "name": "Sam" }, "reviewers": [{ "id": 7 }], "web_url": "u2", "source_branch": "b" },
        ]));
        let page = serde_json::to_string(
            &GitLabPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("merge-requests"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(
            page.find("Theirs").unwrap() < page.find("Mine").unwrap(),
            "waiting on you first: {page}"
        );
        assert!(
            page.contains("Approve !2") && !page.contains("Approve !1"),
            "{page}"
        );
        host.answer("POST", "merge_requests/2/approve", 201, json!({}));
        let ask = |action: &str, params: Value| ActionRequest {
            page: String::new(),
            action: action.to_string(),
            params: params.as_object().unwrap().clone(),
            ..Default::default()
        };
        assert!(
            GitLabPlugin
                .action(&host, ask("mr.approve", json!({ "iid": 2 })))
                .unwrap()
                .refresh
        );
        host.answer("GET", "pipelines", 200, json!([{ "id": 99, "status": "failed", "ref": "main", "web_url": "p", "source": "push" }]));
        let page = serde_json::to_string(
            &GitLabPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("pipelines"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(page.contains("Retry pipeline 99"), "{page}");
        host.answer("POST", "pipelines/99/retry", 201, json!({}));
        assert!(
            GitLabPlugin
                .action(&host, ask("pipeline.retry", json!({ "id": 99 })))
                .unwrap()
                .refresh
        );
    }

    /// The branch's merge request shows under the branch picker, with its pipeline; none: no card.
    #[test]
    fn the_branchs_merge_request_shows_under_the_branch_picker() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "merge_requests",
            200,
            json!([{ "iid": 3, "title": "Add it", "state": "opened", "web_url": "w" }]),
        );
        host.answer("GET", "merge_requests/3", 200, json!({ "iid": 3, "title": "Add it", "state": "opened", "web_url": "w", "head_pipeline": { "status": "failed" } }));
        let card = serde_json::to_string(
            &GitLabPlugin
                .branch_info(
                    &host,
                    BranchInfoRequest {
                        branch: String::from("feature"),
                    },
                )
                .unwrap()
                .unwrap(),
        )
        .unwrap();
        assert!(
            card.contains("Open") && card.contains("!3 Add it") && card.contains("Pipeline failed"),
            "{card}"
        );
        host.answer("GET", "merge_requests", 200, json!([]));
        assert!(
            GitLabPlugin
                .branch_info(
                    &host,
                    BranchInfoRequest {
                        branch: String::from("feature")
                    }
                )
                .unwrap()
                .is_none()
        );
    }

    /// Task Proxy's Release tab makes a release with its notes, its tag at the default branch; GitLab has no drafts,
    /// so one asked for as a draft is refused before anything is sent.
    #[test]
    fn a_release_is_made_with_the_notes_written_in_task_proxy() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "projects/acme%2Fshop",
            200,
            json!({ "default_branch": "main" }),
        );
        host.answer(
            "POST",
            "releases",
            201,
            json!({ "name": "v2.4.0", "tag_name": "v2.4.0", "_links": { "self": "https://gitlab.com/acme/shop/-/releases/v2.4.0" } }),
        );
        let ask = CreateReleaseRequest {
            repo: String::new(),
            tag: String::from("v2.4.0"),
            name: String::new(),
            body: String::from("### Fixed\n\n- Login"),
            target: None,
            draft: false,
            prerelease: false,
        };
        let made = GitLabPlugin.create_release(&host, ask.clone()).unwrap();
        assert_eq!(
            made,
            CreatedRelease {
                name: "v2.4.0".into(),
                tag: "v2.4.0".into(),
                url: "https://gitlab.com/acme/shop/-/releases/v2.4.0".into(),
                draft: false
            }
        );
        let sent: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(
            sent,
            json!({ "tag_name": "v2.4.0", "name": "v2.4.0", "description": "### Fixed\n\n- Login", "ref": "main" })
        );
        let count = host.sent.borrow().len();
        let draft = CreateReleaseRequest { draft: true, ..ask };
        assert!(
            GitLabPlugin
                .create_release(&host, draft)
                .unwrap_err()
                .0
                .contains("no draft releases")
        );
        assert_eq!(host.sent.borrow().len(), count, "nothing sent");
    }

    /// A merge request opens from the branch into the default branch, a draft marked so; one already open is answered.
    #[test]
    fn a_merge_request_is_opened_or_the_open_one_answered() {
        let host = FakeHost::connected();
        host.answer("GET", "merge_requests", 200, json!([]));
        host.answer(
            "GET",
            "projects/acme%2Fshop",
            200,
            json!({ "default_branch": "main" }),
        );
        host.answer(
            "POST",
            "merge_requests",
            201,
            json!({ "iid": 5, "web_url": "https://gitlab.com/acme/shop/-/merge_requests/5" }),
        );
        let ask = OpenPullRequest {
            repo: String::new(),
            branch: String::from("feature"),
            base: None,
            title: String::from("Add it"),
            body: String::new(),
            draft: true,
        };
        let opened = GitLabPlugin.open_pull(&host, ask.clone()).unwrap();
        assert_eq!(
            (
                opened.number.as_str(),
                opened.title.as_str(),
                opened.existing
            ),
            ("5", "Draft: Add it", false)
        );
        let made: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(
            (
                made["source_branch"].as_str(),
                made["target_branch"].as_str()
            ),
            (Some("feature"), Some("main"))
        );
        host.answer(
            "GET",
            "merge_requests",
            200,
            json!([{ "iid": 5, "title": "Add it", "web_url": "w" }]),
        );
        assert!(GitLabPlugin.open_pull(&host, ask).unwrap().existing);
        let empty = FakeHost::default();
        let page = serde_json::to_string(
            &GitLabPlugin
                .render(
                    &empty,
                    RenderRequest {
                        page: String::from("issues"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(page.contains("needs a personal access token"));
    }
}
