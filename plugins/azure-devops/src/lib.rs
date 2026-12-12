//! Azure DevOps for Task Proxy: your Azure Boards work items (and, for Task Proxy's commits, the tickets they're
//! linked to as `AB#123`, with a comment once a commit is pushed), the project's active pull requests (and opening one
//! from Git Across Repos), and its recent pipeline runs. The organization and project come from the project's git
//! remotes on Azure DevOps; the personal access token is the plugin's one setting. The sprint board (`board`) shows the
//! default team's current sprint, and a work item opened from it or My Work Items (`item`) has its assignee, estimates
//! and story points edited in place.
mod board;
mod client;
mod item;

use client::{AzureDevOps, Repo, encode};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Column, Node, TableRow};
use taskproxy_plugin_sdk::*;

pub struct AzureDevOpsPlugin;

/// The most work items, pull requests or runs listed.
const MOST: usize = 50;

fn settings_button() -> Node {
    ui::button(
        Action::host("Open Azure DevOps settings", HostAction::OpenSettings).icon("gear"),
        "primary",
    )
}

/// Shown on every page until the token is set.
fn setup() -> Node {
    ui::stack(vec![
        ui::notice(
            "Azure DevOps needs a personal access token before it can connect.",
            "info",
        ),
        ui::markdown(
            "1. In Azure DevOps, open **User settings**, **Personal access tokens**, and create one with **Work Items** (Read & write), **Code** (Read & write), **Build** (Read) and **Project and Team** (Read).\n2. In the plugin's settings, enter it.\n\nThe organization and project come from this project's git remotes on dev.azure.com or visualstudio.com. The token is saved encrypted with your other Task Proxy secrets, and only this plugin can read it.",
        ),
        ui::toolbar(vec![settings_button()]),
    ])
}

fn open(url: &str, label: &str) -> Node {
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

/// Work items: WIQL for yours not closed, optionally holding `search` in their title (an id typed finds that one).
pub fn work_query(search: &str, everyone: bool) -> String {
    let search = search.trim();
    let whose = if everyone {
        ""
    } else {
        " AND [System.AssignedTo] = @Me"
    };
    let mut query = format!(
        "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @Project{whose} AND [System.State] NOT IN ('Closed', 'Done', 'Removed')"
    );
    if let Ok(id) = search
        .trim_start_matches("AB#")
        .trim_start_matches('#')
        .parse::<u64>()
    {
        query = format!(
            "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @Project AND [System.Id] = {id}"
        );
    } else if !search.is_empty() {
        query.push_str(&format!(
            " AND [System.Title] CONTAINS '{}'",
            search.replace('\'', "''")
        ));
    }
    query.push_str(" ORDER BY [System.ChangedDate] DESC");
    query
}

/// A work item's id from a ticket's key (`42`, or `AB#42`).
fn work_item_id(key: &str) -> Result<u64> {
    key.trim_start_matches("AB#")
        .parse()
        .map_err(|_| Error(format!("{key} isn't a work item's id.")))
}

/// Your work items (`everyone`'s, not only yours) matching `search`: id, title, type and state.
fn work_items(
    az: &AzureDevOps,
    repo: &Repo,
    search: &str,
    everyone: bool,
) -> Result<Vec<(u64, String, String, String)>> {
    let found = az.post(
        repo.api("wit/wiql"),
        &json!({ "query": work_query(search, everyone) }),
    )?;
    let ids: Vec<u64> = found["workItems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["id"].as_u64())
        .take(MOST)
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let list = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    // (One deleted or hidden since the query is left out, not failing the rest)
    let items = az.get(repo.api(&format!("wit/workitems?ids={list}&fields=System.Title,System.State,System.WorkItemType&errorPolicy=omit")))?;
    let found: Vec<(u64, String, String, String)> = items["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| {
            let f = &w["fields"];
            Some((
                w["id"].as_u64()?,
                f["System.Title"].as_str().unwrap_or_default().to_string(),
                f["System.WorkItemType"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                f["System.State"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect();
    // A process's own finished states (not named Closed, Done or Removed) left out by their category
    let mut finished: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for kind in found
        .iter()
        .map(|w| w.2.clone())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let states = az
            .get(repo.api(&format!("wit/workitemtypes/{}/states", encode(&kind))))
            .unwrap_or_default();
        let done = states["value"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| matches!(s["category"].as_str(), Some("Completed" | "Removed")))
            .filter_map(|s| s["name"].as_str().map(String::from))
            .collect();
        finished.insert(kind, done);
    }
    Ok(found
        .into_iter()
        .filter(|w| !finished.get(&w.2).is_some_and(|done| done.contains(&w.3)))
        .collect())
}

fn work_page(az: &AzureDevOps, repo: &Repo) -> Result<Node> {
    let items = work_items(az, repo, "", false)?;
    if items.is_empty() {
        return Ok(ui::empty(
            "No open work items are assigned to you in this project.",
        ));
    }
    let rows = items
        .into_iter()
        .map(|(id, title, kind, state)| {
            // (Its state changed in place: the choices asked for only when it's clicked)
            let state = Node::Select {
                text: state,
                theme: String::from("info"),
                options: Action::new("state.options", format!("Change AB#{id}'s state"))
                    .param("id", id),
                action: Action::new("state.set", format!("Change AB#{id}'s state")).param("id", id),
            };
            // (The row opens the work item beside the list, to change its assignee and estimates)
            TableRow {
                cells: vec![
                    open(
                        &repo.web(&format!("_workitems/edit/{id}")),
                        &format!("AB#{id}"),
                    ),
                    ui::text(title),
                    ui::muted(kind),
                    state,
                ],
                action: Some(Action::new("item.open", format!("Open AB#{id}")).param("id", id)),
                theme: String::new(),
            }
        })
        .collect();
    Ok(ui::stack(vec![
        ui::muted(format!("{} in {}", "Assigned to you", repo.project)),
        Node::Table {
            columns: ["Item", "Title", "Type", "State"]
                .into_iter()
                .map(Column::from)
                .collect(),
            rows,
            angled: false,
        },
    ]))
}

fn pulls_page(az: &AzureDevOps, repo: &Repo) -> Result<Node> {
    let found = az.get(repo.api("git/pullrequests?searchCriteria.status=active&$top=50"))?;
    let rows: Vec<TableRow> = found["value"]
        .as_array()
        .into_iter()
        .flatten()
        .take(MOST)
        .map(|p| {
            let id = p["pullRequestId"].as_u64().unwrap_or(0);
            let repo_name = p["repository"]["name"].as_str().unwrap_or(&repo.name);
            let url = repo.web(&format!("_git/{}/pullrequest/{id}", encode(repo_name)));
            let branch = p["sourceRefName"]
                .as_str()
                .unwrap_or_default()
                .trim_start_matches("refs/heads/")
                .to_string();
            TableRow {
                cells: vec![
                    open(&url, &format!("!{id}")),
                    ui::text(p["title"].as_str().unwrap_or_default()),
                    ui::muted(branch),
                    ui::muted(p["createdBy"]["displayName"].as_str().unwrap_or_default()),
                    ui::text(reviewers_text(&p["reviewers"])),
                ],
                action: None,
                theme: if p["isDraft"] == true {
                    String::from("secondary")
                } else {
                    String::new()
                },
            }
        })
        .collect();
    if rows.is_empty() {
        return Ok(ui::empty("No pull requests are open in this project."));
    }
    Ok(Node::Table {
        columns: ["Pull request", "Title", "Branch", "By", "Reviewers"]
            .into_iter()
            .map(Column::from)
            .collect(),
        rows,
        angled: false,
    })
}

/// What a reviewer's vote says, as Azure DevOps names it.
pub fn vote_text(vote: i64) -> &'static str {
    match vote {
        10 => "approved",
        5 => "approved with suggestions",
        -5 => "waiting for the author",
        -10 => "rejected",
        _ => "no vote yet",
    }
}

/// A pull request's reviewers and their votes: `Sam (approved), Lee (no vote yet)`; required ones marked.
pub fn reviewers_text(reviewers: &Value) -> String {
    let said: Vec<String> = reviewers
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            format!(
                "{}{} ({})",
                r["displayName"].as_str().unwrap_or("Someone"),
                if r["isRequired"] == true {
                    ", required"
                } else {
                    ""
                },
                vote_text(r["vote"].as_i64().unwrap_or(0))
            )
        })
        .collect();
    if said.is_empty() {
        String::from("None")
    } else {
        said.join(", ")
    }
}

/// A work item's state changed in place: the states its type has (`state.options`), and one chosen (`state.set`).
fn state_action(
    az: &AzureDevOps,
    repo: &Repo,
    request: &ActionRequest,
) -> Result<Option<ActionResult>> {
    if !request.action.starts_with("state.") {
        return Ok(None);
    }
    let id = request
        .params
        .get("id")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::new("Which work item?"))?;
    match request.action.as_str() {
        "state.options" => {
            let item =
                az.get(repo.api(&format!("wit/workitems/{id}?fields=System.WorkItemType")))?;
            let kind = item
                .pointer("/fields/System.WorkItemType")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let states = az.get(repo.api(&format!("wit/workitemtypes/{}/states", encode(kind))))?;
            let choices = states["value"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s["name"].as_str())
                .map(|name| Choice::new(name, name))
                .collect();
            Ok(Some(ActionResult::options(choices)))
        }
        "state.set" => {
            let state = request
                .form
                .get("value")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::new("Choose a state."))?;
            az.patch(
                repo.api(&format!("wit/workitems/{id}")),
                &json!([{ "op": "add", "path": "/fields/System.State", "value": state }]),
            )?;
            Ok(Some(ActionResult::refresh()))
        }
        _ => Ok(None),
    }
}

fn pipelines_page(az: &AzureDevOps, repo: &Repo) -> Result<Node> {
    let found = az.get(repo.api("build/builds?$top=25&queryOrder=queueTimeDescending"))?;
    let rows: Vec<TableRow> = found["value"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|b| {
            let status = b["status"].as_str().unwrap_or_default();
            let result = b["result"].as_str().unwrap_or(status);
            let theme = match result {
                "succeeded" => "success",
                "failed" => "danger",
                "partiallySucceeded" | "canceled" => "warning",
                _ => "info",
            };
            let url = b["_links"]["web"]["href"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let number = b["buildNumber"].as_str().unwrap_or_default().to_string();
            TableRow {
                cells: vec![
                    ui::badge(result, theme),
                    ui::text(b["definition"]["name"].as_str().unwrap_or_default()),
                    // (Opened only where the address is Azure DevOps' own: it comes from the answer)
                    if client::is_azure_address(&url) {
                        open(&url, &number)
                    } else {
                        ui::text(number)
                    },
                    ui::muted(
                        b["sourceBranch"]
                            .as_str()
                            .unwrap_or_default()
                            .trim_start_matches("refs/heads/"),
                    ),
                ],
                action: None,
                theme: if result == "failed" {
                    String::from("danger")
                } else {
                    String::new()
                },
            }
        })
        .collect();
    if rows.is_empty() {
        return Ok(ui::empty("No pipeline runs yet in this project."));
    }
    Ok(Node::Table {
        columns: ["Result", "Pipeline", "Run", "Branch"]
            .into_iter()
            .map(Column::from)
            .collect(),
        rows,
        angled: false,
    })
}

/// The comment noting a pushed commit on a work item: its short id (linked when its address is known), branch and
/// message.
pub fn commit_comment(request: &TicketCommitRequest) -> String {
    let short: String = request.commit.chars().take(7).collect();
    let id = match &request.url {
        // (Linked only to a web address: the comment is HTML, where any other kind could run on a click)
        Some(url) if url.starts_with("https://") || url.starts_with("http://") => format!(
            "<a href=\"{}\">{}</a>",
            escape(url).replace('"', "&quot;"),
            escape(&short)
        ),
        _ => escape(&short),
    };
    let branch = if request.branch.is_empty() {
        String::new()
    } else {
        format!(" on {}", escape(&request.branch))
    };
    format!("Commit {id}{branch}: {}", escape(request.message.trim()))
}

/// A time as people say it: `1h 30m`, `45m`.
pub fn time_text(seconds: u64) -> String {
    let minutes = seconds / 60;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// Text for Azure DevOps' HTML comments.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>")
}

/// The repository a folder of the project names in its remotes, for opening a pull request there.
fn repo_of(host: &dyn Host, folder: &str) -> Result<Repo> {
    host.git_remotes()?
        .into_iter()
        .find(|r| r.repo == folder)
        .and_then(|r| {
            r.remotes
                .iter()
                .filter(|m| m.name == "origin")
                .chain(r.remotes.iter())
                .find_map(|m| Repo::parse(&m.url))
        })
        .ok_or_else(|| Error::new("This repo's remotes aren't on Azure DevOps."))
}

/// The card under the Git Controller's branch picker: the branch's newest pull request, its state and reviewers.
fn branch_card(az: &AzureDevOps, repo: &Repo, branch: &str) -> Result<Option<Node>> {
    let source = format!("refs/heads/{branch}");
    let found = az.get(repo.api(&format!("git/repositories/{}/pullrequests?searchCriteria.sourceRefName={}&searchCriteria.status=all&$top=1", encode(&repo.name), encode(&source))))?;
    let Some(p) = found["value"].as_array().and_then(|v| v.first()) else {
        return Ok(None);
    };
    let id = p["pullRequestId"].as_u64().unwrap_or(0);
    let (state, theme) = match (
        p["status"].as_str().unwrap_or_default(),
        p["isDraft"] == true,
    ) {
        ("completed", _) => ("Completed", "primary"),
        ("abandoned", _) => ("Abandoned", "secondary"),
        (_, true) => ("Draft", "secondary"),
        _ => ("Active", "success"),
    };
    let url = repo.web(&format!("_git/{}/pullrequest/{id}", encode(&repo.name)));
    Ok(Some(ui::stack(vec![
        ui::row(vec![
            ui::badge(state, theme),
            open(
                &url,
                &format!("!{id} {}", p["title"].as_str().unwrap_or_default()),
            ),
        ]),
        ui::muted(format!("Reviewers: {}", reviewers_text(&p["reviewers"]))),
    ])))
}

impl Plugin for AzureDevOpsPlugin {
    fn branch_info(&self, host: &dyn Host, request: BranchInfoRequest) -> Result<Option<Node>> {
        let Some(az) = AzureDevOps::connect(host)? else {
            return Ok(None);
        };
        let Ok(repo) = az.repo() else { return Ok(None) };
        branch_card(&az, &repo, &request.branch)
    }

    fn render(&self, host: &dyn Host, request: RenderRequest) -> Result<Node> {
        let Some(az) = AzureDevOps::connect(host)? else {
            return Ok(setup());
        };
        let repo = match az.repo() {
            Ok(repo) => repo,
            Err(err) => return Ok(ui::notice(err.0, "info")),
        };
        let page = match request.page.as_str() {
            "work" => work_page(&az, &repo),
            "pulls" => pulls_page(&az, &repo),
            "pipelines" => pipelines_page(&az, &repo),
            "board" => board::page(host, &az, &repo),
            "item" => item::page(&az, &repo, &request),
            other => return Err(Error(format!("Azure DevOps has no page named {other}."))),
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
        let az = AzureDevOps::connect(host)?.ok_or_else(|| {
            Error::new("Enter the Azure DevOps token in the plugin's settings first.")
        })?;
        let repo = az.repo()?;
        if let Some(result) = state_action(&az, &repo, &request)? {
            return Ok(result);
        }
        if let Some(result) = board::action(host, &az, &repo, &request)? {
            return Ok(result);
        }
        if let Some(result) = item::action(&az, &repo, &request)? {
            return Ok(result);
        }
        Err(Error(format!(
            "Azure DevOps does not know the action {}.",
            request.action
        )))
    }

    fn tickets(&self, host: &dyn Host, request: TicketsRequest) -> Result<Vec<Ticket>> {
        let Some(az) = AzureDevOps::connect(host)? else {
            return Ok(Vec::new());
        };
        let repo = az.repo()?;
        Ok(work_items(&az, &repo, &request.search, request.everyone)?
            .into_iter()
            .map(|(id, title, _, _)| Ticket {
                key: id.to_string(),
                title,
                url: repo.web(&format!("_workitems/edit/{id}")),
                reference: format!("AB#{id}"),
            })
            .collect())
    }

    fn ticket_commit(&self, host: &dyn Host, request: TicketCommitRequest) -> Result<()> {
        let az = AzureDevOps::connect(host)?.ok_or_else(|| {
            Error::new("Enter the Azure DevOps token in the plugin's settings first.")
        })?;
        // (The commit's own repo's project, not whichever is selected now)
        let repo = repo_of(host, &request.repo).or_else(|_| az.repo())?;
        let id = work_item_id(&request.key)?;
        az.post(
            repo.api(&format!("wit/workItems/{id}/comments"))
                .replace("api-version=7.1", "api-version=7.1-preview.4"),
            &json!({ "text": commit_comment(&request) }),
        )?;
        if let Some(state) = request.move_to.as_deref().filter(|s| !s.is_empty()) {
            az.patch(
                repo.api(&format!("wit/workitems/{id}")),
                &json!([{ "op": "add", "path": "/fields/System.State", "value": state }]),
            )?;
        }
        Ok(())
    }

    /// A comment from one of Task Proxy's agents, as the user let it: its text escaped, its lines kept.
    fn ticket_comment(&self, host: &dyn Host, request: TicketCommentRequest) -> Result<()> {
        let az = AzureDevOps::connect(host)?.ok_or_else(|| {
            Error::new("Enter the Azure DevOps token in the plugin's settings first.")
        })?;
        let repo = az.repo()?;
        let id = work_item_id(&request.key)?;
        if request.text.trim().is_empty() {
            return Err(Error::new("The comment is empty."));
        }
        let text = escape(request.text.trim());
        az.post(
            repo.api(&format!("wit/workItems/{id}/comments"))
                .replace("api-version=7.1", "api-version=7.1-preview.4"),
            &json!({ "text": text }),
        )?;
        Ok(())
    }

    /// Time spent on a work item: added to its Completed Work (hours), taken off its Remaining Work, with a comment.
    fn ticket_time(&self, host: &dyn Host, request: TicketTimeRequest) -> Result<()> {
        let az = AzureDevOps::connect(host)?.ok_or_else(|| {
            Error::new("Enter the Azure DevOps token in the plugin's settings first.")
        })?;
        let repo = az.repo()?;
        let id = work_item_id(&request.key)?;
        let item = az.get(repo.api(&format!("wit/workitems/{id}?fields=Microsoft.VSTS.Scheduling.CompletedWork,Microsoft.VSTS.Scheduling.RemainingWork")))?;
        let hours = request.seconds as f64 / 3600.0;
        let field = |name: &str| {
            item.pointer(&format!("/fields/{name}"))
                .and_then(Value::as_f64)
        };
        let done = field("Microsoft.VSTS.Scheduling.CompletedWork").unwrap_or(0.0) + hours;
        let mut patch = Vec::new();
        // (Refused when the work item changed since it was read, so hours someone else just logged aren't lost)
        if let Some(rev) = item["rev"].as_u64() {
            patch.push(json!({ "op": "test", "path": "/rev", "value": rev }));
        }
        patch.push(json!({ "op": "add", "path": "/fields/Microsoft.VSTS.Scheduling.CompletedWork", "value": (done * 100.0).round() / 100.0 }));
        if let Some(left) =
            field("Microsoft.VSTS.Scheduling.RemainingWork").filter(|_| request.lower_remaining)
        {
            patch.push(json!({ "op": "add", "path": "/fields/Microsoft.VSTS.Scheduling.RemainingWork", "value": ((left - hours).max(0.0) * 100.0).round() / 100.0 }));
        }
        az.patch(
            repo.api(&format!("wit/workitems/{id}")),
            &Value::Array(patch),
        )?;
        if !request.comment.trim().is_empty() {
            let text = format!(
                "{} spent: {}",
                time_text(request.seconds),
                escape(request.comment.trim())
            );
            az.post(
                repo.api(&format!("wit/workItems/{id}/comments"))
                    .replace("api-version=7.1", "api-version=7.1-preview.4"),
                &json!({ "text": text }),
            )?;
        }
        Ok(())
    }

    /// The states the work item's type has, other than the one it's in: a state's name is its id.
    fn ticket_moves(
        &self,
        host: &dyn Host,
        request: TicketMovesRequest,
    ) -> Result<Vec<TicketMove>> {
        let Some(az) = AzureDevOps::connect(host)? else {
            return Ok(Vec::new());
        };
        let repo = az.repo()?;
        let id = work_item_id(&request.key)?;
        let item = az.get(repo.api(&format!(
            "wit/workitems/{id}?fields=System.WorkItemType,System.State"
        )))?;
        let (kind, now) = (
            item.pointer("/fields/System.WorkItemType")
                .and_then(Value::as_str)
                .unwrap_or(""),
            item.pointer("/fields/System.State")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        if kind.is_empty() {
            return Ok(Vec::new());
        }
        let states = az.get(repo.api(&format!("wit/workitemtypes/{}/states", encode(kind))))?;
        Ok(states["value"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["name"].as_str())
            .filter(|name| *name != now)
            .map(|name| TicketMove {
                id: name.to_string(),
                name: name.to_string(),
            })
            .collect())
    }

    fn open_pull(&self, host: &dyn Host, request: OpenPullRequest) -> Result<OpenedPull> {
        let az = AzureDevOps::connect(host)?.ok_or_else(|| {
            Error::new("Enter the Azure DevOps token in the plugin's settings first.")
        })?;
        let repo = repo_of(host, &request.repo)?;
        let source = format!("refs/heads/{}", request.branch);
        if request.base.as_deref().map(str::trim) == Some(request.branch.as_str()) {
            return Err(Error(format!(
                "{} is the branch it would merge into.",
                request.branch
            )));
        }
        let web = |id: u64| repo.web(&format!("_git/{}/pullrequest/{id}", encode(&repo.name)));
        // (One already open for the branch is answered, not opened again)
        let open_now = az.get(repo.api(&format!("git/repositories/{}/pullrequests?searchCriteria.sourceRefName={}&searchCriteria.status=active", encode(&repo.name), encode(&source))))?;
        if let Some(p) = open_now["value"].as_array().and_then(|v| v.first()) {
            let id = p["pullRequestId"].as_u64().unwrap_or(0);
            return Ok(OpenedPull {
                number: id.to_string(),
                title: p["title"].as_str().unwrap_or_default().to_string(),
                url: web(id),
                existing: true,
            });
        }
        let target = match request.base.as_deref().filter(|b| !b.trim().is_empty()) {
            Some(base) => format!("refs/heads/{}", base.trim()),
            None => az.get(repo.api(&format!("git/repositories/{}", encode(&repo.name))))?["defaultBranch"].as_str().unwrap_or("refs/heads/main").to_string(),
        };
        if target == source {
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
        let made = az.post(repo.api(&format!("git/repositories/{}/pullrequests", encode(&repo.name))), &json!({ "sourceRefName": source, "targetRefName": target, "title": title, "description": request.body, "isDraft": request.draft }))?;
        let id = made["pullRequestId"].as_u64().unwrap_or(0);
        Ok(OpenedPull {
            number: id.to_string(),
            title,
            url: web(id),
            existing: false,
        })
    }
}

export_plugin!(AzureDevOpsPlugin);

/// A stand-in for Task Proxy, for tests, which never run as WebAssembly.
#[cfg(not(target_arch = "wasm32"))]
pub mod testing {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Answers HTTP requests from canned responses by method and the address without its query, and keeps what was
    /// sent.
    #[derive(Default)]
    pub struct FakeHost {
        pub vars: HashMap<String, String>,
        pub answers: RefCell<HashMap<String, (u16, Value)>>,
        pub sent: RefCell<Vec<HttpRequest>>,
        pub remotes: Vec<GitRepo>,
        /// The plugin's own storage.
        pub store: RefCell<HashMap<String, Value>>,
    }

    impl FakeHost {
        /// With a token, in a project whose own repo's origin is dev.azure.com/acme/Shop/_git/web.
        pub fn connected() -> Self {
            FakeHost {
                vars: HashMap::from([(client::TOKEN.to_string(), String::from("pat"))]),
                remotes: vec![GitRepo {
                    repo: String::new(),
                    selected: true,
                    branch: Some(String::from("main")),
                    remotes: vec![GitRemote {
                        name: String::from("origin"),
                        url: String::from("https://acme@dev.azure.com/acme/Shop/_git/web"),
                    }],
                }],
                ..Default::default()
            }
        }

        /// The answer for a method and the address's path after `https://dev.azure.com/acme/Shop/_apis/`, such as
        /// `POST wit/wiql`; for an address outside the project's API, its path after `https://dev.azure.com/acme/`,
        /// such as `GET _apis/projects/Shop` or `GET Shop/team-1/_apis/work/teamsettings/iterations`.
        pub fn answer(&self, method: &str, path: &str, status: u16, body: Value) {
            self.answers
                .borrow_mut()
                .insert(format!("{method} {path}"), (status, body));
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
            Ok(Some(String::from("main")))
        }
        fn now_ms(&self) -> Result<u64> {
            Ok(0)
        }
        fn git_remotes(&self) -> Result<Vec<GitRepo>> {
            Ok(self.remotes.clone())
        }
        fn http(&self, request: &HttpRequest) -> Result<HttpResponse> {
            self.sent.borrow_mut().push(request.clone());
            let path = request
                .url
                .strip_prefix("https://dev.azure.com/acme/Shop/_apis/")
                .or_else(|| request.url.strip_prefix("https://dev.azure.com/acme/"))
                .unwrap_or(&request.url);
            let path = path.split('?').next().unwrap_or(path);
            let key = format!("{} {}", request.method, path);
            let (status, body) = self
                .answers
                .borrow()
                .get(&key)
                .cloned()
                .ok_or_else(|| Error(format!("No answer set for {key}")))?;
            Ok(HttpResponse {
                status,
                body: body.to_string(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeHost;
    use super::*;

    #[test]
    fn work_items_are_searched_by_title_or_id() {
        assert!(
            work_query("", false).contains("[System.AssignedTo] = @Me")
                && work_query("", false).ends_with("ORDER BY [System.ChangedDate] DESC")
        );
        assert!(work_query("login's", false).contains("[System.Title] CONTAINS 'login''s'"));
        assert!(work_query("AB#42", false).contains("[System.Id] = 42"));
        assert!(
            !work_query("checkout", true).contains("@Me")
                && work_query("checkout", true).contains("CONTAINS 'checkout'"),
            "everyone's"
        );
    }

    /// Your work items are listed as tickets named `AB#id`, and a pushed commit is commented on one.
    #[test]
    fn work_items_are_tickets_and_a_pushed_commit_is_commented() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "wit/wiql",
            200,
            json!({ "workItems": [{ "id": 42 }] }),
        );
        host.answer("GET", "wit/workitems", 200, json!({ "value": [{ "id": 42, "fields": { "System.Title": "Fix the login", "System.State": "Active", "System.WorkItemType": "Bug" } }] }));
        host.answer("POST", "wit/workItems/42/comments", 200, json!({ "id": 1 }));
        let tickets = AzureDevOpsPlugin
            .tickets(
                &host,
                TicketsRequest {
                    search: String::new(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(
            (
                tickets[0].key.as_str(),
                tickets[0].reference.as_str(),
                tickets[0].url.as_str()
            ),
            (
                "42",
                "AB#42",
                "https://dev.azure.com/acme/Shop/_workitems/edit/42"
            )
        );
        let request = TicketCommitRequest {
            key: String::from("42"),
            branch: String::from("main"),
            commit: String::from("0123456789"),
            message: String::from("AB#42 Fix <login>"),
            url: Some(String::from(
                "https://dev.azure.com/acme/Shop/_git/web/commit/0123456789",
            )),
            ..Default::default()
        };
        AzureDevOpsPlugin
            .ticket_commit(&host, request.clone())
            .unwrap();
        let sent = host.sent.borrow();
        let last = sent.last().unwrap();
        assert!(
            last.url
                .ends_with("wit/workItems/42/comments?api-version=7.1-preview.4"),
            "{}",
            last.url
        );
        assert!(
            last.headers
                .get("Authorization")
                .is_some_and(|a| a == "Basic OnBhdA==")
        );
        assert_eq!(
            commit_comment(&request),
            "Commit <a href=\"https://dev.azure.com/acme/Shop/_git/web/commit/0123456789\">0123456</a> on main: AB#42 Fix &lt;login&gt;"
        );
    }

    /// Time is added to Completed Work and taken off Remaining Work; finished states of a process's own are left out of
    /// the list; a 203 (Azure's sign-in page) reads as the token refused; a URL can't break the comment's markup.
    #[test]
    fn an_agents_comment_is_added_escaped() {
        let host = FakeHost::connected();
        host.answer("POST", "wit/workItems/42/comments", 200, json!({ "id": 1 }));
        AzureDevOpsPlugin
            .ticket_comment(
                &host,
                TicketCommentRequest {
                    key: String::from("AB#42"),
                    text: String::from("Fixed <b>\nIn review"),
                },
            )
            .unwrap();
        let body: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(body["text"], "Fixed &lt;b&gt;<br>In review");
    }

    #[test]
    fn time_is_logged_finished_states_left_out_and_a_refused_token_said() {
        let host = FakeHost::connected();
        host.answer("GET", "wit/workitems/42", 200, json!({ "id": 42, "fields": { "Microsoft.VSTS.Scheduling.CompletedWork": 1.5, "Microsoft.VSTS.Scheduling.RemainingWork": 1.0 } }));
        host.answer("PATCH", "wit/workitems/42", 200, json!({ "id": 42 }));
        host.answer("POST", "wit/workItems/42/comments", 200, json!({ "id": 1 }));
        AzureDevOpsPlugin
            .ticket_time(
                &host,
                TicketTimeRequest {
                    key: String::from("42"),
                    seconds: 5400,
                    started: 0,
                    comment: String::from("Login <fix>"),
                    lower_remaining: true,
                },
            )
            .unwrap();
        let sent = host.sent.borrow().clone();
        let patch: Value = serde_json::from_str(sent[1].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            (patch[0]["value"].as_f64(), patch[1]["value"].as_f64()),
            (Some(3.0), Some(0.0))
        );
        assert!(
            sent[2]
                .body
                .as_deref()
                .unwrap()
                .contains("1h 30m spent: Login &lt;fix&gt;")
        );
        // Asked to leave the remaining estimate: only Completed Work changes
        AzureDevOpsPlugin
            .ticket_time(
                &host,
                TicketTimeRequest {
                    key: String::from("42"),
                    seconds: 5400,
                    started: 0,
                    comment: String::new(),
                    lower_remaining: false,
                },
            )
            .unwrap();
        let patch: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(patch.as_array().map(Vec::len), Some(1), "{patch}");
        host.answer(
            "POST",
            "wit/wiql",
            200,
            json!({ "workItems": [{ "id": 1 }, { "id": 2 }] }),
        );
        host.answer("GET", "wit/workitems", 200, json!({ "value": [{ "id": 1, "fields": { "System.Title": "A", "System.State": "Shipped", "System.WorkItemType": "Bug" } }, null, { "id": 2, "fields": { "System.Title": "B", "System.State": "Active", "System.WorkItemType": "Bug" } }] }));
        host.answer("GET", "wit/workitemtypes/Bug/states", 200, json!({ "value": [{ "name": "Active", "category": "InProgress" }, { "name": "Shipped", "category": "Completed" }] }));
        let tickets = AzureDevOpsPlugin
            .tickets(&host, TicketsRequest::default())
            .unwrap();
        assert_eq!(
            tickets.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(),
            ["2"]
        );
        assert!(
            host.sent
                .borrow()
                .iter()
                .any(|r| r.url.contains("errorPolicy=omit"))
        );
        host.answer("GET", "build/builds", 203, json!("<html>sign in</html>"));
        let page = serde_json::to_string(
            &AzureDevOpsPlugin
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
        assert!(page.contains("did not accept the token"), "{page}");
        let request = TicketCommitRequest {
            commit: String::from("abc"),
            url: Some(String::from("https://x/\"><script>")),
            ..Default::default()
        };
        assert!(
            !commit_comment(&request).contains("\"><script>"),
            "{}",
            commit_comment(&request)
        );
    }

    /// Time is added to the work item as it was read: one changed since is refused by Azure DevOps, not overwritten.
    #[test]
    fn time_is_added_only_to_the_work_item_as_it_was_read() {
        let host = FakeHost::connected();
        host.answer("GET", "wit/workitems/42", 200, json!({ "id": 42, "rev": 7, "fields": { "Microsoft.VSTS.Scheduling.CompletedWork": 1.0 } }));
        host.answer("PATCH", "wit/workitems/42", 200, json!({ "id": 42 }));
        AzureDevOpsPlugin
            .ticket_time(
                &host,
                TicketTimeRequest {
                    key: String::from("42"),
                    seconds: 3600,
                    started: 0,
                    comment: String::new(),
                    lower_remaining: true,
                },
            )
            .unwrap();
        let patch: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(
            patch,
            json!([
                { "op": "test", "path": "/rev", "value": 7 },
                { "op": "add", "path": "/fields/Microsoft.VSTS.Scheduling.CompletedWork", "value": 2.0 }
            ])
        );
    }

    /// A run's address and a commit's are only linked when they are web addresses, a run's Azure DevOps' own.
    #[test]
    fn addresses_from_answers_and_remotes_are_linked_only_when_safe() {
        let host = FakeHost::connected();
        host.answer("GET", "build/builds", 200, json!({ "value": [
            { "buildNumber": "1", "status": "completed", "result": "succeeded", "definition": { "name": "CI" }, "_links": { "web": { "href": "https://evil.example/_build/results?buildId=1" } } },
            { "buildNumber": "2", "status": "completed", "result": "succeeded", "definition": { "name": "CI" }, "_links": { "web": { "href": "https://dev.azure.com/acme/Shop/_build/results?buildId=2" } } }
        ] }));
        let page = serde_json::to_string(
            &AzureDevOpsPlugin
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
        assert!(!page.contains("evil.example"), "{page}");
        assert!(page.contains("buildId=2"), "{page}");
        let request = TicketCommitRequest {
            commit: String::from("abc"),
            url: Some(String::from("javascript:alert(1)")),
            ..Default::default()
        };
        assert_eq!(commit_comment(&request), "Commit abc: ");
    }

    /// A work item moves to one of its type's other states once its commit is noted.
    #[test]
    fn a_work_item_moves_to_another_state_of_its_type() {
        let host = FakeHost::connected();
        host.answer("GET", "wit/workitems/42", 200, json!({ "id": 42, "fields": { "System.WorkItemType": "User Story", "System.State": "Active" } }));
        host.answer(
            "GET",
            "wit/workitemtypes/User%20Story/states",
            200,
            json!({ "value": [{ "name": "New" }, { "name": "Active" }, { "name": "Resolved" }] }),
        );
        host.answer("POST", "wit/workItems/42/comments", 200, json!({ "id": 1 }));
        host.answer("PATCH", "wit/workitems/42", 200, json!({ "id": 42 }));
        let moves = AzureDevOpsPlugin
            .ticket_moves(
                &host,
                TicketMovesRequest {
                    key: String::from("AB#42"),
                },
            )
            .unwrap();
        assert_eq!(
            moves.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            ["New", "Resolved"]
        );
        AzureDevOpsPlugin
            .ticket_commit(
                &host,
                TicketCommitRequest {
                    key: String::from("42"),
                    commit: String::from("0123456"),
                    move_to: Some(String::from("Resolved")),
                    ..Default::default()
                },
            )
            .unwrap();
        let sent = host.sent.borrow();
        let last = sent.last().unwrap();
        assert_eq!(last.method, "PATCH");
        assert!(
            last.headers
                .get("Content-Type")
                .is_some_and(|t| t == "application/json-patch+json")
        );
        let body: Value = serde_json::from_str(last.body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!([{ "op": "add", "path": "/fields/System.State", "value": "Resolved" }])
        );
    }

    /// A work item's state is changed in place: its type's states offered, the one chosen patched, the page drawn again.
    #[test]
    fn a_work_items_state_is_changed_in_place() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "wit/workitems/42",
            200,
            json!({ "id": 42, "fields": { "System.WorkItemType": "Bug" } }),
        );
        host.answer(
            "GET",
            "wit/workitemtypes/Bug/states",
            200,
            json!({ "value": [{ "name": "New" }, { "name": "Active" }, { "name": "Resolved" }] }),
        );
        host.answer("PATCH", "wit/workitems/42", 200, json!({ "id": 42 }));
        let ask = |action: &str, form: Value| ActionRequest {
            page: String::from("work"),
            action: action.to_string(),
            params: json!({ "id": 42 }).as_object().unwrap().clone(),
            form: form.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        };
        let offered = AzureDevOpsPlugin
            .action(&host, ask("state.options", json!({})))
            .unwrap();
        assert_eq!(
            offered
                .options
                .unwrap()
                .iter()
                .map(|c| c.value.clone())
                .collect::<Vec<_>>(),
            ["New", "Active", "Resolved"]
        );
        let set = AzureDevOpsPlugin
            .action(&host, ask("state.set", json!({ "value": "Resolved" })))
            .unwrap();
        assert!(set.refresh);
        let body: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(body[0]["value"], "Resolved");
        assert!(
            AzureDevOpsPlugin
                .action(&host, ask("state.set", json!({})))
                .is_err(),
            "a state is chosen"
        );
    }

    /// My Work Items' rows open their work item beside the list, and the board's actions get past the state actions.
    #[test]
    fn my_work_items_rows_open_beside_the_list() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "wit/wiql",
            200,
            json!({ "workItems": [{ "id": 42 }] }),
        );
        host.answer("GET", "wit/workitems", 200, json!({ "value": [{ "id": 42, "fields": { "System.Title": "Fix the login", "System.State": "Active", "System.WorkItemType": "Bug" } }] }));
        host.answer(
            "GET",
            "wit/workitemtypes/Bug/states",
            200,
            json!({ "value": [{ "name": "Active", "category": "InProgress" }] }),
        );
        let page = serde_json::to_value(
            AzureDevOpsPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("work"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            page["children"][1]["rows"][0]["action"],
            json!({ "id": "item.open", "label": "Open AB#42", "params": { "id": 42 } })
        );
        let refresh = ActionRequest {
            page: String::from("board"),
            action: String::from("board.refresh"),
            ..Default::default()
        };
        assert!(AzureDevOpsPlugin.action(&host, refresh).unwrap().refresh);
    }

    /// The branch's pull request shows under the branch picker with its state and reviewers; none: no card.
    #[test]
    fn the_branchs_pull_request_shows_under_the_branch_picker() {
        let host = FakeHost::connected();
        host.answer("GET", "git/repositories/web/pullrequests", 200, json!({ "value": [{ "pullRequestId": 4, "title": "Add it", "status": "active", "reviewers": [{ "displayName": "Sam", "vote": 10 }] }] }));
        let card = serde_json::to_string(
            &AzureDevOpsPlugin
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
            card.contains("Active")
                && card.contains("!4 Add it")
                && card.contains("Sam (approved)"),
            "{card}"
        );
        host.answer(
            "GET",
            "git/repositories/web/pullrequests",
            200,
            json!({ "value": [] }),
        );
        assert!(
            AzureDevOpsPlugin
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

    #[test]
    fn reviewers_votes_are_said_as_azure_devops_names_them() {
        let reviewers = json!([{ "displayName": "Sam", "vote": 10, "isRequired": true }, { "displayName": "Lee", "vote": -5 }, { "displayName": "Kim", "vote": 0 }]);
        assert_eq!(
            reviewers_text(&reviewers),
            "Sam, required (approved), Lee (waiting for the author), Kim (no vote yet)"
        );
        assert_eq!(reviewers_text(&Value::Null), "None");
    }

    /// A pull request is opened from the branch into the repository's default, and one already open is answered.
    #[test]
    fn a_pull_request_is_opened_or_the_open_one_answered() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "git/repositories/web/pullrequests",
            200,
            json!({ "value": [] }),
        );
        host.answer(
            "GET",
            "git/repositories/web",
            200,
            json!({ "defaultBranch": "refs/heads/main" }),
        );
        host.answer(
            "POST",
            "git/repositories/web/pullrequests",
            201,
            json!({ "pullRequestId": 7 }),
        );
        let opened = AzureDevOpsPlugin
            .open_pull(
                &host,
                OpenPullRequest {
                    repo: String::new(),
                    branch: String::from("feature"),
                    base: None,
                    title: String::from("Add search"),
                    body: String::new(),
                    draft: false,
                },
            )
            .unwrap();
        assert_eq!(
            (opened.number.as_str(), opened.url.as_str(), opened.existing),
            (
                "7",
                "https://dev.azure.com/acme/Shop/_git/web/pullrequest/7",
                false
            )
        );
        let body: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(
            (
                body["sourceRefName"].as_str(),
                body["targetRefName"].as_str()
            ),
            (Some("refs/heads/feature"), Some("refs/heads/main"))
        );
        host.answer(
            "GET",
            "git/repositories/web/pullrequests",
            200,
            json!({ "value": [{ "pullRequestId": 7, "title": "Add search" }] }),
        );
        let again = AzureDevOpsPlugin
            .open_pull(
                &host,
                OpenPullRequest {
                    repo: String::new(),
                    branch: String::from("feature"),
                    base: None,
                    title: String::new(),
                    body: String::new(),
                    draft: false,
                },
            )
            .unwrap();
        assert!(again.existing);
        assert!(
            AzureDevOpsPlugin
                .open_pull(
                    &host,
                    OpenPullRequest {
                        repo: String::new(),
                        branch: String::from("main"),
                        base: Some(String::from("main")),
                        title: String::new(),
                        body: String::new(),
                        draft: false
                    }
                )
                .is_err()
        );
    }

    /// The pages list work items, pull requests and pipeline runs; without a token they say how to set one.
    #[test]
    fn pages_list_and_ask_for_the_token_first() {
        let empty = FakeHost::default();
        let page = serde_json::to_string(
            &AzureDevOpsPlugin
                .render(
                    &empty,
                    RenderRequest {
                        page: String::from("work"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(page.contains("needs a personal access token"));
        let host = FakeHost::connected();
        host.answer("GET", "build/builds", 200, json!({ "value": [{ "buildNumber": "20261207.1", "status": "completed", "result": "failed", "definition": { "name": "CI" }, "sourceBranch": "refs/heads/main", "_links": { "web": { "href": "https://dev.azure.com/acme/Shop/_build/results?buildId=9" } } }] }));
        let page = serde_json::to_string(
            &AzureDevOpsPlugin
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
        assert!(
            page.contains("20261207.1") && page.contains("failed") && page.contains("CI"),
            "{page}"
        );
        host.answer("GET", "git/pullrequests", 200, json!({ "value": [{ "pullRequestId": 3, "title": "Docs", "sourceRefName": "refs/heads/docs", "createdBy": { "displayName": "Sam" }, "repository": { "name": "web" } }] }));
        let page = serde_json::to_string(
            &AzureDevOpsPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("pulls"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(
            page.contains("!3")
                && page.contains("Docs")
                && page.contains("/_git/web/pullrequest/3"),
            "{page}"
        );
    }
}
