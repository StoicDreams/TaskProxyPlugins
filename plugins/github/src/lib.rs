//! GitHub for Task Proxy: the project's issues and pull requests with their reviews, Actions runs and their logs,
//! releases, a branch for each issue, review comments beside each file's diff in the Git Controller, the branch's
//! pull request and issue under its branch picker, and GitHub's notifications in Task Proxy's alerts.
mod cache;
mod card;
mod client;
mod issues;
mod logs;
mod notify;
mod pulls;
mod releases;
mod repo;
mod threads;
mod util;
mod workflows;
mod yaml;

use client::{GitHub, Problem};
use taskproxy_plugin_sdk::ui::{self, Action, Node};
use taskproxy_plugin_sdk::*;

pub struct GitHubPlugin;

/// Every page, so an action can only open one of them.
pub const PAGES: &[&str] = &[
    "issues",
    "all-issues",
    "new-issue",
    "issue",
    "pulls",
    "pull",
    "new-pull",
    "actions",
    "run",
    "log",
    "dispatch",
    "releases",
    "release",
    "new-release",
];

fn settings_button() -> Node {
    ui::button(
        Action::host("Open GitHub settings", HostAction::OpenSettings).icon("gear"),
        "primary",
    )
}

/// Shown on every page until the token is set.
fn setup() -> Node {
    ui::stack(vec![
        ui::notice("GitHub needs a token before it can connect.", "info"),
        ui::markdown(
            "1. Open [GitHub's token settings](https://github.com/settings/personal-access-tokens) and create a \
             token.\n   - **Fine-grained:** choose the repositories, and give it read and write access to Issues, \
             Pull requests, Actions, and Contents.\n   - **Classic:** give it the `repo` scope, and \
             `notifications` for GitHub's notifications in Task Proxy's alerts, which fine-grained tokens can't \
             read.\n2. In the plugin's settings, enter the token.\n\nThe token is saved encrypted with your \
             other Task Proxy secrets, and only this plugin can read it. The repository comes from the \
             project's git remotes on github.com.",
        ),
        ui::toolbar(vec![settings_button()]),
    ])
}

/// A page that could not be drawn, saying why and what to do, or the error itself when there is nothing to do.
fn problem_page(error: Error) -> Result<Node> {
    if repo::is_no_remote(&error) {
        return Ok(ui::notice(error.0, "info"));
    }
    match client::problem(&error) {
        Problem::Settings => Ok(ui::stack(vec![
            ui::notice(error.0, "warning"),
            ui::toolbar(vec![settings_button()]),
        ])),
        Problem::RateLimit => Ok(ui::notice(error.0, "warning")),
        Problem::Other => Err(error),
    }
}

impl Plugin for GitHubPlugin {
    fn render(&self, host: &dyn Host, request: RenderRequest) -> Result<Node> {
        let Some(github) = GitHub::connect(host)? else {
            return Ok(setup());
        };
        let p = &request.params;
        let drawn = match request.page.as_str() {
            "issues" => issues::list_page(&github, issues::List::Mine, p),
            "all-issues" => issues::list_page(&github, issues::List::All, p),
            "issue" => issues::page(&github, p),
            "new-issue" => issues::new_page(&github, p),
            "pulls" => pulls::list_page(&github, p),
            "pull" => pulls::page(&github, p),
            "new-pull" => pulls::new_page(&github, p),
            "actions" => workflows::runs(&github, p),
            "run" => workflows::run(&github, p),
            "log" => workflows::log(&github, p),
            "dispatch" => workflows::dispatch(&github, p),
            "releases" => releases::list_page(&github, p),
            "release" => releases::page(&github, p),
            "new-release" => releases::new_page(&github, p),
            other => return Err(Error(format!("GitHub has no page named {}.", other))),
        };
        drawn.or_else(problem_page)
    }

    fn action(&self, host: &dyn Host, request: ActionRequest) -> Result<ActionResult> {
        let Some(github) = GitHub::connect(host)? else {
            return Ok(ActionResult::ui(setup()));
        };
        if let Some(result) = go(&request)? {
            return Ok(result);
        }
        if let Some(result) = repo::action(host, &request)? {
            return Ok(result);
        }
        let handled = match request.action.split('.').next().unwrap_or("") {
            "issues" | "issue" | "comment" | "people" => issues::action(&github, &request)?,
            "pulls" | "pr" => pulls::action(&github, &request)?,
            "thread" => threads::action(&github, &request)?,
            "runs" | "run" | "log" | "dispatch" => workflows::action(&github, &request)?,
            "release" | "releases" => releases::action(&github, &request)?,
            _ => None,
        };
        handled.ok_or_else(|| {
            Error(format!(
                "GitHub does not know the action {}.",
                request.action
            ))
        })
    }

    fn branch_info(&self, host: &dyn Host, request: BranchInfoRequest) -> Result<Option<Node>> {
        match GitHub::connect(host)? {
            Some(github) => card::branch_info(&github, &request.branch),
            None => Ok(None),
        }
    }

    fn file_notes(&self, host: &dyn Host, request: FileNotesRequest) -> Result<Option<Node>> {
        match GitHub::connect(host)? {
            Some(github) => threads::file_notes(&github, &request),
            None => Ok(None),
        }
    }

    fn open_pull(&self, host: &dyn Host, request: OpenPullRequest) -> Result<OpenedPull> {
        match GitHub::connect(host)? {
            Some(github) => pulls::open(&github, &request),
            None => Err(Error::new(
                "GitHub needs a token for this project. Set it up in Tools > Plugins.",
            )),
        }
    }

    fn create_release(
        &self,
        host: &dyn Host,
        request: CreateReleaseRequest,
    ) -> Result<CreatedRelease> {
        match GitHub::connect(host)? {
            Some(github) => releases::create(&github, &request),
            None => Err(Error::new(
                "GitHub needs a token for this project. Set it up in Tools > Plugins.",
            )),
        }
    }

    fn notifications(
        &self,
        host: &dyn Host,
        _request: NotificationsRequest,
    ) -> Result<Vec<Notification>> {
        match GitHub::connect(host)? {
            Some(github) => notify::list_for_project(&github),
            None => Ok(Vec::new()),
        }
    }

    fn notification_read(&self, host: &dyn Host, request: NotificationReadRequest) -> Result<()> {
        match GitHub::connect(host)? {
            Some(github) => notify::mark_read(&github, &request.id),
            None => Ok(()),
        }
    }
}

/// Links that open a page: `go` in place, `side` beside the current one, as an issue beside its list. The page is
/// `to`, and the other params are its own.
fn go(request: &ActionRequest) -> Result<Option<ActionResult>> {
    if request.action != "go" && request.action != "side" {
        return Ok(None);
    }
    let to = util::param(&request.params, "to");
    if !PAGES.contains(&to.as_str()) {
        return Err(Error(format!("GitHub has no page named {}.", to)));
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

/// An action that opens one of the plugin's pages in place.
pub fn go_to(label: impl Into<String>, page: &str, pairs: &[(&str, &str)]) -> Action {
    let mut action = Action::new("go", label).param("to", page);
    for (key, value) in pairs.iter().filter(|(_, value)| !value.is_empty()) {
        action = action.param(key, *value);
    }
    action
}

/// An action that opens one of the plugin's pages beside the current one.
pub fn side(label: impl Into<String>, page: &str, pairs: &[(&str, &str)]) -> Action {
    let mut action = go_to(label, page, pairs);
    action.id = "side".into();
    action
}

/// Opens a GitHub address in the browser, only when it is GitHub's own.
pub fn open_on_github(url: &str) -> Option<Node> {
    url.starts_with("https://github.com/").then(|| {
        ui::button(
            Action::host(
                "Open on GitHub",
                HostAction::OpenUrl {
                    url: url.to_string(),
                },
            )
            .icon("arrow-corner-from-square"),
            "",
        )
    })
}

export_plugin!(GitHubPlugin);

/// A stand-in for Task Proxy, for tests and the demo, which never run as WebAssembly.
#[cfg(not(target_arch = "wasm32"))]
pub mod testing {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    /// Answers HTTP requests from canned responses by method and path (after `https://api.github.com`), and keeps
    /// storage in memory, so pages and actions can be tested without Task Proxy or GitHub.
    #[derive(Default)]
    pub struct FakeHost {
        pub vars: HashMap<String, String>,
        pub answers: RefCell<HashMap<String, (u16, Value)>>,
        /// Answers chosen by a piece of the request body, checked first, for GraphQL queries.
        pub body_answers: RefCell<Vec<(String, String, u16, Value)>>,
        pub sent: RefCell<Vec<HttpRequest>>,
        pub store: RefCell<HashMap<String, Value>>,
        pub now: Cell<u64>,
        /// The repos `git_remotes` lists. `None` answers with an error, as a Task Proxy before spec 0.1.4 does.
        pub remotes: RefCell<Option<Vec<GitRepo>>>,
        pub branch: RefCell<Option<String>>,
        /// What `ai_write` answers. `None` refuses, as when AI is off for plugins.
        pub ai: RefCell<Option<String>>,
        /// What `ai_write` was asked, as instructions and text.
        pub ai_asked: RefCell<Vec<(String, String)>>,
    }

    impl FakeHost {
        /// Set up with a token, in a project whose own repo's `origin` is github.com/acme/app on `main`.
        pub fn connected() -> Self {
            let host = FakeHost {
                vars: HashMap::from([(client::TOKEN.to_string(), "test-token".to_string())]),
                ..Default::default()
            };
            host.now
                .set(util::parse_time("2026-11-11T16:42:00Z").unwrap());
            *host.remotes.borrow_mut() = Some(vec![GitRepo {
                repo: String::new(),
                selected: true,
                branch: Some("main".into()),
                remotes: vec![GitRemote {
                    name: "origin".into(),
                    url: "https://github.com/acme/app.git".into(),
                }],
            }]);
            *host.branch.borrow_mut() = Some("main".into());
            host
        }

        /// The answer for a method and path, such as `GET /repos/acme/app/issues`. An answer without a query answers
        /// every query of that path not answered with one.
        pub fn answer(&self, method: &str, path: &str, status: u16, body: Value) {
            self.answers
                .borrow_mut()
                .insert(format!("{} {}", method, path), (status, body));
        }

        /// An answer whose body is text, such as a log or a file.
        pub fn answer_text(&self, method: &str, path: &str, status: u16, text: &str) {
            self.answer(method, path, status, Value::String(text.to_string()));
        }

        /// The answer for a method and path whose body contains `needle`, as a GraphQL query's name.
        pub fn answer_when(
            &self,
            method: &str,
            path: &str,
            needle: &str,
            status: u16,
            body: Value,
        ) {
            self.body_answers.borrow_mut().push((
                format!("{} {}", method, path),
                needle.to_string(),
                status,
                body,
            ));
        }

        /// The requests sent, as `METHOD /path?query`.
        pub fn sent_paths(&self) -> Vec<String> {
            self.sent
                .borrow()
                .iter()
                .map(|request| {
                    format!(
                        "{} {}",
                        request.method,
                        request
                            .url
                            .strip_prefix(client::API)
                            .unwrap_or(&request.url)
                    )
                })
                .collect()
        }

        /// The body of the last request sent to a method and path, as JSON.
        pub fn sent_body(&self, method: &str, path: &str) -> Option<Value> {
            self.sent
                .borrow()
                .iter()
                .rev()
                .find(|request| {
                    request.method == method
                        && request
                            .url
                            .strip_prefix(client::API)
                            .unwrap_or(&request.url)
                            == path
                })
                .and_then(|request| serde_json::from_str(request.body.as_deref()?).ok())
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
            Ok(self.now.get())
        }
        fn host_info(&self) -> Result<HostInfo> {
            Ok(HostInfo {
                app: "0.1.200".into(),
                spec: "0.1.4".into(),
                platform: "linux".into(),
            })
        }
        fn git_remotes(&self) -> Result<Vec<GitRepo>> {
            self.remotes.borrow().clone().ok_or_else(|| {
                Error::new(
                    "This version of Task Proxy can't list the project's repos. Update Task Proxy.",
                )
            })
        }
        fn ai_write(&self, instructions: &str, text: &str) -> Result<String> {
            self.ai_asked
                .borrow_mut()
                .push((instructions.to_string(), text.to_string()));
            self.ai.borrow().clone().ok_or_else(|| {
                Error::new("AI is off for plugins. Turn it on in Task Proxy's AI settings.")
            })
        }
        fn http(&self, request: &HttpRequest) -> Result<HttpResponse> {
            self.sent.borrow_mut().push(request.clone());
            let path = request
                .url
                .strip_prefix(client::API)
                .unwrap_or(&request.url);
            let key = format!("{} {}", request.method, path);
            let without_query = key.split('?').next().unwrap_or(&key).to_string();
            let sent_body = request.body.clone().unwrap_or_default();
            let by_body = self
                .body_answers
                .borrow()
                .iter()
                .find(|(at, needle, ..)| at == &key && sent_body.contains(needle.as_str()))
                .map(|(_, _, status, body)| (*status, body.clone()));
            let answers = self.answers.borrow();
            let (status, body) = by_body
                .or_else(|| answers.get(&key).cloned())
                .or_else(|| answers.get(&without_query).cloned())
                .ok_or_else(|| Error(format!("No answer set for {}", key)))?;
            Ok(HttpResponse {
                status,
                body: match body {
                    Value::Null => String::new(),
                    Value::String(text) => text,
                    other => other.to_string(),
                },
            })
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod demo;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub use crate::testing::FakeHost;

    pub fn render(host: &FakeHost, page: &str, params: Value) -> Result<Node> {
        GitHubPlugin.render(
            host,
            RenderRequest {
                page: page.into(),
                params: params.as_object().cloned().unwrap_or_default(),
            },
        )
    }

    pub fn act(
        host: &FakeHost,
        page: &str,
        action: &str,
        params: Value,
        form: Value,
    ) -> Result<ActionResult> {
        GitHubPlugin.action(
            host,
            ActionRequest {
                page: page.into(),
                page_params: Map::new(),
                action: action.into(),
                params: params.as_object().cloned().unwrap_or_default(),
                form: form.as_object().cloned().unwrap_or_default(),
            },
        )
    }

    /// A node as JSON text, to check what it shows.
    pub fn shown(node: &impl serde::Serialize) -> String {
        serde_json::to_string(node).unwrap()
    }

    /// Every action in a node, wherever it is, to check what each one sends and asks.
    pub fn actions(node: &Value) -> Vec<Value> {
        let mut found = Vec::new();
        fn walk(value: &Value, found: &mut Vec<Value>) {
            match value {
                Value::Object(map) => {
                    if map.contains_key("label")
                        && (map.contains_key("id") || map.contains_key("host"))
                    {
                        found.push(value.clone());
                    }
                    for child in map.values() {
                        walk(child, found);
                    }
                }
                Value::Array(list) => list.iter().for_each(|child| walk(child, found)),
                _ => {}
            }
        }
        walk(node, &mut found);
        found
    }

    /// The action with this id, from a node.
    pub fn action_named(node: &impl serde::Serialize, id: &str) -> Value {
        actions(&serde_json::to_value(node).unwrap())
            .into_iter()
            .find(|action| action["id"] == id)
            .unwrap_or_else(|| panic!("no action {} in {}", id, shown(node)))
    }

    #[test]
    fn without_a_token_every_page_shows_setup() {
        let host = FakeHost::default();
        for page in PAGES {
            let text = shown(&render(&host, page, json!({})).unwrap());
            assert!(text.contains("GitHub needs a token"), "{}: {}", page, text);
            assert!(text.contains("openSettings"), "{}", text);
        }
        assert_eq!(
            GitHubPlugin
                .branch_info(
                    &host,
                    BranchInfoRequest {
                        branch: "12-fix".into()
                    }
                )
                .unwrap(),
            None
        );
        assert_eq!(
            GitHubPlugin
                .file_notes(
                    &host,
                    FileNotesRequest {
                        repo: String::new(),
                        branch: Some("x".into()),
                        path: "a.rs".into()
                    }
                )
                .unwrap(),
            None
        );
        assert!(
            GitHubPlugin
                .notifications(&host, NotificationsRequest {})
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_refused_token_offers_the_settings_and_a_project_without_github_says_so() {
        let host = FakeHost::connected();
        host.answer("GET", "/user", 401, json!({ "message": "Bad credentials" }));
        let text = shown(&render(&host, "issues", json!({})).unwrap());
        assert!(
            text.contains("GitHub did not accept the token."),
            "{}",
            text
        );
        assert!(text.contains("openSettings"), "{}", text);
        *host.remotes.borrow_mut() = Some(Vec::new());
        let text = shown(&render(&host, "all-issues", json!({})).unwrap());
        assert!(
            text.contains("This project has no GitHub repository."),
            "{}",
            text
        );
        // A Task Proxy before spec 0.1.4 can't list the remotes, which the page says.
        *host.remotes.borrow_mut() = None;
        assert!(
            render(&host, "pulls", json!({}))
                .unwrap_err()
                .0
                .contains("Update Task Proxy")
        );
    }

    #[test]
    fn unknown_pages_and_actions_are_errors() {
        let host = FakeHost::connected();
        assert!(render(&host, "nope", json!({})).is_err());
        assert!(act(&host, "issues", "nope", json!({}), json!({})).is_err());
        // Links open only the plugin's own pages.
        assert!(
            act(
                &host,
                "issues",
                "go",
                json!({ "to": "elsewhere" }),
                json!({})
            )
            .is_err()
        );
        let opened = act(
            &host,
            "issues",
            "side",
            json!({ "to": "issue", "repo": "acme/app", "number": "3" }),
            json!({}),
        )
        .unwrap();
        let navigate = opened.navigate.unwrap();
        assert_eq!(navigate.page, "issue");
        assert!(navigate.side);
        assert_eq!(
            navigate.params,
            json!({ "repo": "acme/app", "number": "3" })
                .as_object()
                .cloned()
                .unwrap()
        );
    }

    #[test]
    fn the_manifest_matches_the_plugin() {
        let manifest: Value = serde_json::from_str(include_str!("../plugin.json")).unwrap();
        // GitHub needs spec 0.1.4's remotes, commit message lines, AI drafts, redirects, and file notes.
        assert_eq!(manifest["spec"], json!(["0.1.4"]));
        assert_eq!(manifest["apiVersion"], API_VERSION);
        assert_eq!(manifest["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(manifest["id"], "github");
        assert_eq!(manifest["permissions"]["hosts"], json!(["api.github.com"]));
        let declared: Vec<&str> = manifest["permissions"]["variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|variable| variable["key"].as_str().unwrap())
            .collect();
        assert_eq!(declared, vec![client::TOKEN]);
        assert_eq!(manifest["permissions"]["variables"][0]["secret"], true);
        assert_eq!(
            manifest["permissions"]["git"],
            json!(["currentBranch", "createBranch", "remotes", "commitMessage"])
        );
        assert_eq!(manifest["permissions"]["ai"], json!(["write"]));
        assert_eq!(
            manifest["contributes"],
            json!([
                "gitBranchInfo",
                "gitFileNotes",
                "notifications",
                "pullRequests",
                "releases"
            ])
        );
        let pages: Vec<&str> = manifest["pages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|page| page["id"].as_str().unwrap())
            .collect();
        let mut expected = PAGES.to_vec();
        expected.sort();
        let mut listed = pages.clone();
        listed.sort();
        assert_eq!(listed, expected);
        let from_text: Vec<&Value> = manifest["pages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|page| page["fromText"] == true)
            .collect();
        assert_eq!(from_text.len(), 1);
        assert_eq!(from_text[0]["id"], "new-issue");
    }
}
