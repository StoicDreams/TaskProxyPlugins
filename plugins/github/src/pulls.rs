//! Pull requests: the open ones with their reviewers, review, checks, and whether they can merge; one with its
//! description, checks, reviews, commits, and files changed with review threads beside their lines; reviews and
//! merging; and New pull request from the current branch, with a description the user's AI can draft.
use crate::cache;
use crate::client::GitHub;
use crate::issues::{comment_field, comments};
use crate::repo::{self, Context, Slug};
use crate::threads::{self, Thread};
use crate::util::{
    cut, duration, encode, form, form_bool, form_raw, list, number, param, params, text, when,
};
use crate::{go_to, open_on_github, side};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Column, Field, FieldKind, Node, TableRow};
use taskproxy_plugin_sdk::{
    ActionRequest, ActionResult, Error, Map, OpenPullRequest, OpenedPull, Result, Value, json,
};

const PER_PAGE: u64 = 25;

/// What the list's GraphQL search asks of each pull request, and the branch card too.
pub const PULL_FIELDS: &str = "number title url isDraft state updatedAt headRefName baseRefName mergeable reviewDecision \
    author { login } \
    reviewRequests(first: 10) { nodes { requestedReviewer { __typename ... on User { login } ... on Team { name } ... on Bot { login } } } } \
    latestReviews(first: 10) { nodes { author { login } state } } \
    commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }";

/// The pull request whose head is `owner:branch` for the repository the branch is in: looked for in a fork's parent
/// first, where its pull requests go, then in the repository itself. `states` limits it, such as `states: [OPEN], `,
/// and `fields` are what to read of it. Answers the repository it is in, and it.
pub fn branch_pull(
    github: &GitHub,
    head: &Slug,
    branch: &str,
    query_name: &str,
    states: &str,
    fields: &str,
) -> Result<Option<(Slug, Value)>> {
    let info = cache::repo_info(github, head)?;
    let mut repos: Vec<Slug> = info.parent.into_iter().collect();
    repos.push(head.clone());
    let query = format!(
        "query {}($owner: String!, $name: String!, $branch: String!) {{ repository(owner: $owner, name: $name) \
         {{ pullRequests(headRefName: $branch, {}first: 20, orderBy: {{ field: CREATED_AT, direction: DESC }}) \
         {{ nodes {{ headRepositoryOwner {{ login }} {} }} }} }} }}",
        query_name, states, fields
    );
    for slug in repos {
        let data = github.graphql(
            &query,
            json!({ "owner": slug.owner, "name": slug.name, "branch": branch }),
        )?;
        // Another fork's branch of the same name is someone else's pull request.
        let ours = list(&data, "/repository/pullRequests/nodes")
            .iter()
            .find(|pull| {
                let owner = text(pull, "/headRepositoryOwner/login");
                owner.is_empty() || owner.eq_ignore_ascii_case(&head.owner)
            });
        if let Some(pull) = ours {
            return Ok(Some((slug, pull.clone())));
        }
    }
    Ok(None)
}

/// Checks as a badge's text and theme, from GraphQL's rollup state.
pub fn checks_badge(pull: &Value) -> (String, &'static str) {
    match text(pull, "/commits/nodes/0/commit/statusCheckRollup/state").as_str() {
        "SUCCESS" => ("Checks passing".into(), "success"),
        "FAILURE" | "ERROR" => ("Checks failing".into(), "danger"),
        "PENDING" | "EXPECTED" => ("Checks running".into(), "warning"),
        _ => ("No checks".into(), "secondary"),
    }
}

/// The review decision as a badge's text and theme.
pub fn review_badge(pull: &Value) -> (String, &'static str) {
    match text(pull, "/reviewDecision").as_str() {
        "APPROVED" => ("Approved".into(), "success"),
        "CHANGES_REQUESTED" => ("Changes requested".into(), "danger"),
        "REVIEW_REQUIRED" => ("Review required".into(), "warning"),
        _ => ("No review needed".into(), "secondary"),
    }
}

fn merge_badge(pull: &Value) -> (String, &'static str) {
    match text(pull, "/mergeable").as_str() {
        "MERGEABLE" => ("Can merge".into(), "success"),
        "CONFLICTING" => ("Conflicts".into(), "danger"),
        _ => ("Checking".into(), "secondary"),
    }
}

/// Who reviews it: those who did with what they said, then those asked.
fn reviewers(pull: &Value) -> String {
    let mut people: Vec<String> = list(pull, "/latestReviews/nodes")
        .iter()
        .map(|review| {
            let said = match text(review, "/state").as_str() {
                "APPROVED" => "approved",
                "CHANGES_REQUESTED" => "asked for changes",
                "DISMISSED" => "dismissed",
                _ => "commented",
            };
            format!("{} {}", text(review, "/author/login"), said)
        })
        .collect();
    for request in list(pull, "/reviewRequests/nodes") {
        let who = Some(text(request, "/requestedReviewer/login"))
            .filter(|login| !login.is_empty())
            .unwrap_or_else(|| text(request, "/requestedReviewer/name"));
        if !who.is_empty() {
            people.push(format!("{} asked", who));
        }
    }
    if people.is_empty() {
        "Nobody yet".into()
    } else {
        people.join(", ")
    }
}

/// Which pull requests the list shows.
fn show_query(show: &str, slug: &Slug) -> String {
    let mine = match show {
        "mine" => " author:@me",
        "review" => " review-requested:@me",
        _ => "",
    };
    format!(
        "repo:{} is:pr is:open{} sort:updated-desc",
        slug.text(),
        mine
    )
}

/// A GraphQL cursor from a page's address: base64 and a few more.
fn cursor(text: &str) -> Option<String> {
    ((1..=200).contains(&text.len())
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=_:-".contains(&b)))
    .then(|| text.to_string())
}

/// The open pull requests, all of them, yours, or those waiting for your review.
pub fn list_page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let show = match param(page_params, "show").as_str() {
        "mine" => "mine",
        "review" => "review",
        _ => "open",
    };
    let after = cursor(&param(page_params, "after"));
    let query = format!(
        "query PullRequestList($q: String!, $after: String) {{ search(query: $q, type: ISSUE, first: {}, after: $after) \
         {{ issueCount pageInfo {{ hasNextPage endCursor }} nodes {{ ... on PullRequest {{ {} }} }} }} }}",
        PER_PAGE, PULL_FIELDS
    );
    let data = github.graphql(
        &query,
        json!({ "q": show_query(show, &slug), "after": after }),
    )?;
    let total = data
        .pointer("/search/issueCount")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let pulls = list(&data, "/search/nodes");
    let now = github.host.now_ms()?;
    let mut children = Vec::new();
    if let Some(picker) = context.picker("pulls") {
        children.push(picker);
    }
    children.push(Node::Form {
        fields: vec![
            Field::new(FieldKind::Select, "show", "Show")
                .options(vec![
                    Choice::new("open", "Open pull requests"),
                    Choice::new("mine", "Opened by you"),
                    Choice::new("review", "Waiting for your review"),
                ])
                .value(show),
        ],
        submit: Action::new("pulls.show", "Refresh")
            .icon("refresh")
            .param("repo", slug.text()),
        cancel: None,
        buttons: vec![ui::button(
            go_to("New pull request", "new-pull", &[("repo", &slug.text())]).icon("plus"),
            "secondary",
        )],
        children: Vec::new(),
        inline: true,
        changed: Some(
            Action::new("pulls.show", "Show")
                .icon("magnifying-glass")
                .param("repo", slug.text()),
        ),
    });
    if pulls.is_empty() {
        children.push(ui::empty(match show {
            "mine" => {
                "You have no open pull requests here. Open one from a branch with New pull request."
            }
            "review" => "Nobody is waiting for your review here.",
            _ => "No pull requests are open. Open one from a branch with New pull request.",
        }));
    } else {
        let rows = pulls
            .iter()
            .map(|pull| {
                let n = text(pull, "/number");
                let (checks, checks_theme) = checks_badge(pull);
                let (review, review_theme) = review_badge(pull);
                let (merge, merge_theme) = merge_badge(pull);
                let title = text(pull, "/title");
                TableRow {
                    cells: vec![
                        ui::text(format!("#{}", n)),
                        Node::Clip {
                            text: if pull.get("isDraft") == Some(&json!(true)) {
                                format!("Draft: {}", title)
                            } else {
                                title
                            },
                            max: 60,
                            tip: 200,
                            action: None,
                            always: false,
                            muted: false,
                            theme: String::new(),
                        },
                        ui::text(text(pull, "/author/login")),
                        crate::util::clip(reviewers(pull), 40),
                        ui::badge(review, review_theme),
                        ui::badge(checks, checks_theme),
                        ui::badge(merge, merge_theme),
                        ui::muted(when(&text(pull, "/updatedAt"), now)),
                    ],
                    action: Some(side(
                        format!("Open #{}", n),
                        "pull",
                        &[("repo", &slug.text()), ("number", &n)],
                    )),
                    theme: if checks_theme == "danger" {
                        "danger".into()
                    } else {
                        String::new()
                    },
                }
            })
            .collect();
        children.push(Node::Table {
            columns: [
                "#",
                "Title",
                "Author",
                "Reviewers",
                "Review",
                "Checks",
                "Merge",
                "Updated",
            ]
            .into_iter()
            .map(Column::from)
            .collect(),
            rows,
            angled: false,
        });
    }
    let mut paging = vec![ui::muted(format!("{} open", total))];
    if after.is_some() {
        paging.push(ui::link(
            "First page",
            go_to(
                "First page",
                "pulls",
                &[("repo", &slug.text()), ("show", show)],
            ),
        ));
    }
    if data.pointer("/search/pageInfo/hasNextPage") == Some(&json!(true)) {
        let end = text(&data, "/search/pageInfo/endCursor");
        paging.push(ui::link(
            "Next page",
            go_to(
                "Next page",
                "pulls",
                &[("repo", &slug.text()), ("show", show), ("after", &end)],
            ),
        ));
    }
    children.push(ui::row(paging));
    Ok(ui::stack(children))
}

fn pull_number(page_params: &Map<String, Value>) -> Result<u64> {
    let given = param(page_params, "number");
    number(&given).ok_or_else(|| Error(format!("'{}' is not a pull request number.", given)))
}

fn state_badge(pull: &Value) -> Node {
    if pull.get("merged") == Some(&json!(true)) {
        ui::badge("Merged", "primary")
    } else if text(pull, "/state") == "closed" {
        ui::badge("Closed", "secondary")
    } else if pull.get("draft") == Some(&json!(true)) {
        ui::badge("Draft", "secondary")
    } else {
        ui::badge("Open", "success")
    }
}

fn method_label(method: &str) -> &'static str {
    match method {
        "squash" => "Squash and merge",
        "rebase" => "Rebase and merge",
        _ => "Create a merge commit",
    }
}

/// Merging, when it can: a button for each method the repository allows, each asking first.
fn merge_part(pull: &Value, slug: &Slug, n: u64, methods: &[String]) -> Node {
    if pull.get("merged") == Some(&json!(true)) {
        return ui::notice(
            format!("Merged into {}.", text(pull, "/base/ref")),
            "success",
        );
    }
    if text(pull, "/state") == "closed" {
        return ui::notice("This pull request is closed.", "info");
    }
    if pull.get("draft") == Some(&json!(true)) {
        return ui::notice(
            "This is a draft. Mark it ready for review on GitHub before merging.",
            "info",
        );
    }
    match pull.get("mergeable") {
        Some(Value::Bool(false)) => {
            return ui::notice(
                format!(
                    "This branch has conflicts with {}. Resolve them, then push, before merging.",
                    text(pull, "/base/ref")
                ),
                "warning",
            );
        }
        Some(Value::Bool(true)) => {}
        _ => {
            return ui::notice(
                "GitHub is still checking whether this can merge. Refresh in a moment.",
                "info",
            );
        }
    }
    let base = text(pull, "/base/ref");
    let mut buttons: Vec<Node> = methods
        .iter()
        .map(|method| {
            ui::button(
                Action::new("pr.merge", method_label(method))
                    .icon("code-merge")
                    .param("repo", slug.text())
                    .param("number", n.to_string())
                    .param("method", method.clone())
                    .param("sha", text(pull, "/head/sha"))
                    .confirm(format!("{} #{} into {}?", method_label(method), n, base)),
                "primary",
            )
        })
        .collect();
    if text(pull, "/mergeable_state") == "blocked" {
        buttons.insert(
            0,
            ui::muted("Required reviews or checks are missing, so GitHub may refuse to merge."),
        );
    }
    ui::toolbar(buttons)
}

pub fn run_badge(status: &str, conclusion: &str) -> (String, &'static str) {
    match (status, conclusion) {
        ("completed", "success") => ("Passed".into(), "success"),
        ("completed", "failure" | "timed_out" | "startup_failure") => ("Failed".into(), "danger"),
        ("completed", "cancelled") => ("Cancelled".into(), "secondary"),
        ("completed", "skipped") => ("Skipped".into(), "secondary"),
        ("completed", "action_required") => ("Needs action".into(), "warning"),
        ("completed", "neutral") => ("Neutral".into(), "secondary"),
        ("completed", _) => ("Done".into(), "secondary"),
        ("queued" | "waiting" | "pending" | "requested", _) => ("Queued".into(), "warning"),
        _ => ("Running".into(), "warning"),
    }
}

fn checks_section(github: &GitHub, slug: &Slug, sha: &str) -> Result<Node> {
    let found =
        github.get(&slug.api(&format!("commits/{}/check-runs?per_page=100", encode(sha))))?;
    let runs = list(&found, "/check_runs");
    let failing = runs
        .iter()
        .filter(|run| run_badge(&text(run, "/status"), &text(run, "/conclusion")).1 == "danger")
        .count();
    let passing = runs
        .iter()
        .filter(|run| text(run, "/conclusion") == "success")
        .count();
    let rows: Vec<TableRow> = runs
        .iter()
        .map(|run| {
            let (label, theme) = run_badge(&text(run, "/status"), &text(run, "/conclusion"));
            TableRow {
                cells: vec![
                    ui::badge(label, theme),
                    ui::text(text(run, "/name")),
                    ui::muted(duration(
                        &text(run, "/started_at"),
                        &text(run, "/completed_at"),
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
    Ok(Node::Section {
        key: "pull-checks".into(),
        title: "Checks".into(),
        subtitle: Some(format!(
            "{} passing, {} failing, {} in all",
            passing,
            failing,
            runs.len()
        )),
        open: failing > 0,
        children: vec![if rows.is_empty() {
            ui::empty("No checks ran on the latest commit.")
        } else {
            Node::Table {
                columns: vec!["Result".into(), "Check".into(), "Took".into()],
                rows,
                angled: false,
            }
        }],
    })
}

fn reviews_section(github: &GitHub, slug: &Slug, pull: &Value, n: u64, now: u64) -> Result<Node> {
    let found = github.get(&slug.api(&format!("pulls/{}/reviews?per_page=100", n)))?;
    let mut children = Vec::new();
    let mut asked: Vec<String> = list(pull, "/requested_reviewers")
        .iter()
        .map(|user| text(user, "/login"))
        .collect();
    asked.extend(
        list(pull, "/requested_teams")
            .iter()
            .map(|team| text(team, "/name")),
    );
    asked.retain(|who| !who.is_empty());
    if !asked.is_empty() {
        children.push(ui::muted(format!("Waiting for {}.", asked.join(", "))));
    }
    let reviews: Vec<&Value> = list(&found, "")
        .iter()
        .filter(|review| text(review, "/state") != "PENDING")
        .collect();
    if reviews.is_empty() {
        children.push(ui::empty("No reviews yet."));
    }
    for review in &reviews {
        let (said, theme) = match text(review, "/state").as_str() {
            "APPROVED" => ("Approved", "success"),
            "CHANGES_REQUESTED" => ("Changes requested", "danger"),
            "DISMISSED" => ("Dismissed", "secondary"),
            _ => ("Commented", "info"),
        };
        children.push(ui::row(vec![
            ui::strong(text(review, "/user/login")),
            ui::badge(said, theme),
            ui::muted(when(&text(review, "/submitted_at"), now)),
        ]));
        let body = text(review, "/body");
        if !body.trim().is_empty() {
            children.push(ui::markdown(body));
        }
    }
    if text(pull, "/state") == "open" {
        children.push(ui::form(
            vec![
                comment_field(slug, "Your review", ""),
                Field::new(FieldKind::Select, "event", "Review")
                    .options(vec![
                        Choice::new("COMMENT", "Comment"),
                        Choice::new("APPROVE", "Approve"),
                        Choice::new("REQUEST_CHANGES", "Request changes"),
                    ])
                    .value("COMMENT")
                    .required(),
            ],
            Action::new("pr.review", "Submit review")
                .icon("send")
                .param("repo", slug.text())
                .param("number", n.to_string())
                .confirm(format!("Submit your review of #{} on GitHub?", n)),
        ));
    }
    Ok(Node::Section {
        key: "pull-reviews".into(),
        title: "Reviews".into(),
        subtitle: Some(review_summary(&reviews)),
        open: true,
        children,
    })
}

fn review_summary(reviews: &[&Value]) -> String {
    let count = |state: &str| {
        reviews
            .iter()
            .filter(|review| text(review, "/state") == state)
            .count()
    };
    format!(
        "{} approved, {} asked for changes",
        count("APPROVED"),
        count("CHANGES_REQUESTED")
    )
}

fn commits_section(github: &GitHub, slug: &Slug, n: u64, now: u64) -> Result<Node> {
    let found = github.get(&slug.api(&format!("pulls/{}/commits?per_page=100", n)))?;
    let commits = list(&found, "");
    Ok(Node::Section {
        key: "pull-commits".into(),
        title: "Commits".into(),
        subtitle: Some(format!("{}", commits.len())),
        open: false,
        children: vec![commit_table(commits, now)],
    })
}

fn commit_table(commits: &[Value], now: u64) -> Node {
    if commits.is_empty() {
        return ui::empty("No commits.");
    }
    Node::Table {
        columns: vec![
            "Commit".into(),
            "Message".into(),
            "Author".into(),
            "When".into(),
        ],
        rows: commits
            .iter()
            .map(|commit| {
                let message = text(commit, "/commit/message");
                let author = Some(text(commit, "/author/login"))
                    .filter(|login| !login.is_empty())
                    .unwrap_or_else(|| text(commit, "/commit/author/name"));
                TableRow {
                    cells: vec![
                        ui::text(text(commit, "/sha").chars().take(7).collect::<String>()),
                        crate::util::clip(message.lines().next().unwrap_or(""), 60),
                        ui::text(author),
                        ui::muted(when(&text(commit, "/commit/author/date"), now)),
                    ],
                    action: None,
                    theme: String::new(),
                }
            })
            .collect(),
        angled: false,
    }
}

const FILES_PER_PAGE: u64 = 100;

fn files_section(
    github: &GitHub,
    slug: &Slug,
    pull: &Value,
    n: u64,
    page_params: &Map<String, Value>,
    now: u64,
) -> Result<Vec<Node>> {
    let changed = pull
        .get("changed_files")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let pages = changed.div_ceil(FILES_PER_PAGE).max(1);
    let at = number(&param(page_params, "files")).unwrap_or(1).min(pages);
    let files = github.get(&slug.api(&format!(
        "pulls/{}/files?per_page={}&page={}",
        n, FILES_PER_PAGE, at
    )))?;
    let threads = threads::for_pull(github, slug, n)?;
    let mut children = vec![ui::heading(format!("Files changed ({})", changed), 3)];
    if pages > 1 {
        let mut links = Vec::new();
        let link = |label: &str, to: u64| {
            ui::link(
                label.to_string(),
                go_to(
                    label,
                    "pull",
                    &[
                        ("repo", &slug.text()),
                        ("number", &n.to_string()),
                        ("files", &to.to_string()),
                    ],
                ),
            )
        };
        if at > 1 {
            links.push(link("Previous files", at - 1));
        }
        links.push(ui::muted(format!(
            "Files {} to {}",
            (at - 1) * FILES_PER_PAGE + 1,
            (at * FILES_PER_PAGE).min(changed)
        )));
        if at < pages {
            links.push(link("More files", at + 1));
        }
        children.push(ui::row(links));
    }
    let files = list(&files, "");
    if files.is_empty() {
        children.push(ui::empty("No files changed."));
    }
    for file in files {
        let path = text(file, "/filename");
        let on_file: Vec<&Thread> = threads
            .iter()
            .filter(|thread| thread.path == path)
            .collect();
        let open_threads = on_file.iter().filter(|thread| !thread.resolved).count();
        let mut subtitle = format!(
            "{}, +{} −{}",
            text(file, "/status"),
            file.get("additions").and_then(Value::as_u64).unwrap_or(0),
            file.get("deletions").and_then(Value::as_u64).unwrap_or(0)
        );
        if !on_file.is_empty() {
            subtitle.push_str(&format!(
                ", {} {} open",
                open_threads,
                if open_threads == 1 {
                    "thread"
                } else {
                    "threads"
                }
            ));
        }
        let patch = file.get("patch").and_then(Value::as_str);
        children.push(Node::Section {
            key: format!("file:{}", path),
            title: path.clone(),
            subtitle: Some(subtitle),
            open: open_threads > 0,
            children: threads::file_diff(
                patch,
                &on_file,
                slug,
                n,
                now,
                "This diff is too large or binary to show here. Open the pull request on GitHub to see it.",
            ),
        });
    }
    Ok(children)
}

/// One pull request.
pub fn page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let n = pull_number(page_params)?;
    let pull = github.get(&slug.api(&format!("pulls/{}", n)))?;
    let me = cache::me(github)?;
    let info = cache::repo_info(github, &slug)?;
    let now = github.host.now_ms()?;
    let mut toolbar = Vec::new();
    if let Some(open) = open_on_github(&text(&pull, "/html_url")) {
        toolbar.push(open);
    }
    toolbar.push(ui::button(
        Action::new("pr.refresh", "Refresh").icon("refresh"),
        "",
    ));
    let body = text(&pull, "/body");
    let mut children = vec![
        ui::row(vec![
            state_badge(&pull),
            ui::heading(format!("#{} {}", n, text(&pull, "/title")), 2),
        ]),
        ui::muted(format!(
            "{} wants to merge {} into {}, opened {}.",
            text(&pull, "/user/login"),
            text(&pull, "/head/ref"),
            text(&pull, "/base/ref"),
            when(&text(&pull, "/created_at"), now)
        )),
        ui::toolbar(toolbar),
        merge_part(&pull, &slug, n, &info.merge_methods),
        Node::Section {
            key: "pull-description".into(),
            title: "Description".into(),
            subtitle: None,
            open: true,
            children: vec![if body.trim().is_empty() {
                ui::muted("No description.")
            } else {
                ui::markdown(body)
            }],
        },
        checks_section(github, &slug, &text(&pull, "/head/sha"))?,
        reviews_section(github, &slug, &pull, n, now)?,
        commits_section(github, &slug, n, now)?,
    ];
    children.extend(files_section(github, &slug, &pull, n, page_params, now)?);
    let total = pull.get("comments").and_then(Value::as_u64).unwrap_or(0);
    children.extend(comments(github, &slug, n, total, page_params, &me, "pull")?);
    Ok(ui::stack(children))
}

/// The branch a new pull request comes from: the repo's own checked-out branch.
fn head_branch(github: &GitHub, context: &Context) -> Result<Option<String>> {
    if context.repo.selected
        && let Some(branch) = github.host.current_branch()?
    {
        return Ok(Some(branch));
    }
    Ok(context.repo.branch.clone())
}

fn draft_key(slug: &Slug, branch: &str) -> String {
    format!("prDraft:{}:{}", slug.text(), branch)
}

/// A title from a branch's name, such as `Fix the login` from `12-fix-the-login`.
fn title_from_branch(branch: &str) -> String {
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let words: Vec<&str> = last
        .split(['-', '_'])
        .filter(|word| !word.is_empty())
        .collect();
    let words: Vec<&str> = match words.first() {
        Some(first) if first.bytes().all(|b| b.is_ascii_digit()) => words[1..].to_vec(),
        _ => words,
    };
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => branch.to_string(),
    }
}

/// Where a pull request from the context's repository comes from and may go: the repository its branch is in, the
/// repositories it may be opened in (the fork's parent first, then the project's other remotes beside it, then the
/// repository itself), and the one chosen, by default the parent or a remote named `upstream`.
pub struct Route {
    pub head: Slug,
    pub targets: Vec<Slug>,
    pub target: Slug,
}

impl Route {
    /// The head GitHub wants: the branch, or `owner:branch` from a fork.
    pub fn head_ref(&self, branch: &str) -> String {
        if self.target == self.head {
            branch.to_string()
        } else {
            format!("{}:{}", self.head.owner, branch)
        }
    }

    /// The head in a compare URL.
    fn compare_head(&self, branch: &str) -> String {
        if self.target == self.head {
            encode(branch)
        } else {
            format!("{}:{}", encode(&self.head.owner), encode(branch))
        }
    }
}

pub fn route(github: &GitHub, context: &Context, into: &str) -> Result<Route> {
    let head = context
        .repo
        .parent_of
        .clone()
        .unwrap_or_else(|| context.slug().clone());
    let info = cache::repo_info(github, &head)?;
    let mut targets: Vec<Slug> = info.parent.iter().cloned().collect();
    let beside: Vec<&repo::Found> = context
        .all
        .iter()
        .filter(|found| {
            found.folder == context.repo.folder && found.parent_of.is_none() && found.slug != head
        })
        .collect();
    targets.extend(beside.iter().map(|found| found.slug.clone()));
    targets.push(head.clone());
    let mut seen = Vec::new();
    targets.retain(|slug| {
        let new = !seen.contains(slug);
        seen.push(slug.clone());
        new
    });
    let chosen = Slug::parse(into).filter(|slug| targets.contains(slug));
    let target = chosen
        .or_else(|| {
            context
                .repo
                .parent_of
                .as_ref()
                .map(|_| context.slug().clone())
        })
        .or(info.parent)
        .or_else(|| {
            beside
                .iter()
                .find(|found| found.remote == "upstream")
                .map(|found| found.slug.clone())
        })
        .unwrap_or_else(|| head.clone());
    Ok(Route {
        head,
        targets,
        target,
    })
}

/// New pull request from the current branch into the default branch, of the fork's parent for a fork.
pub fn new_page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let mut children = Vec::new();
    if let Some(picker) = context.picker("new-pull") {
        children.push(picker);
    }
    let Some(branch) = head_branch(github, &context)? else {
        children.push(ui::notice(
            "Check out a branch in the Git Controller to open a pull request from it.",
            "info",
        ));
        return Ok(ui::stack(children));
    };
    let route = route(github, &context, &param(page_params, "into"))?;
    let target = route.target.clone();
    let head_ref = route.head_ref(&branch);
    if route.targets.len() > 1 {
        children.push(Node::Form {
            fields: vec![
                Field::new(FieldKind::Select, "into", "Open it in")
                    .options(
                        route
                            .targets
                            .iter()
                            .map(|t| {
                                let label = if *t == route.head {
                                    format!("{} (this repository)", t.text())
                                } else {
                                    t.text()
                                };
                                Choice::new(t.text(), label)
                            })
                            .collect(),
                    )
                    .value(target.text()),
            ],
            submit: Action::new("pr.target", "Show").param("repo", slug.text()),
            cancel: None,
            buttons: Vec::new(),
            children: Vec::new(),
            inline: true,
            changed: None,
        });
    }
    let info = cache::repo_info(github, &target)?;
    let base = Some(param(page_params, "base"))
        .filter(|base| !base.is_empty())
        .unwrap_or(info.default_branch.clone());
    if branch == base && target == route.head {
        children.push(ui::notice(
            format!("{} is the branch it would merge into. Create a branch for your change first, such as from an issue.", branch),
            "info",
        ));
        return Ok(ui::stack(children));
    }
    let open = github.get(&target.api(&format!(
        "pulls?head={}&state=open&per_page=1",
        encode(&format!("{}:{}", route.head.owner, branch))
    )))?;
    if let Some(existing) = list(&open, "").first() {
        let n = text(existing, "/number");
        children.push(ui::notice(
            format!("#{} is already open for {}.", n, branch),
            "info",
        ));
        children.push(ui::link(
            format!("Open #{} {}", n, text(existing, "/title")),
            go_to(
                format!("Open #{}", n),
                "pull",
                &[("repo", &target.text()), ("number", &n)],
            ),
        ));
        return Ok(ui::stack(children));
    }
    let compare = match github.get(&target.api(&format!(
        "compare/{}...{}",
        encode(&base),
        route.compare_head(&branch)
    ))) {
        Ok(compare) => compare,
        Err(error)
            if crate::client::problem(&error) == crate::client::Problem::Settings
                && error.0.starts_with(crate::client::NOT_FOUND) =>
        {
            children.push(ui::notice(
                format!(
                    "GitHub doesn't have {} yet. Push it, then come back.",
                    branch
                ),
                "info",
            ));
            return Ok(ui::stack(children));
        }
        Err(error) => return Err(error),
    };
    let commits = list(&compare, "/commits");
    if commits.is_empty() {
        children.push(ui::notice(
            format!(
                "{} has no commits that {} doesn't. Commit and push your change first.",
                branch, base
            ),
            "info",
        ));
        return Ok(ui::stack(children));
    }
    let now = github.host.now_ms()?;
    let draft = github
        .host
        .store_get(&draft_key(&target, &head_ref))?
        .unwrap_or(Value::Null);
    let (default_title, default_body) = defaults(commits, &branch);
    let title = Some(text(&draft, "/title"))
        .filter(|t| !t.is_empty())
        .unwrap_or(default_title);
    let body = Some(text(&draft, "/body"))
        .filter(|b| !b.is_empty())
        .unwrap_or(default_body);
    let files = list(&compare, "/files");
    children.push(ui::muted(format!(
        "From {} into {}: {} {}, {} {} changed.",
        head_ref,
        if target == route.head {
            base.clone()
        } else {
            format!("{}:{}", target.owner, base)
        },
        commits.len(),
        if commits.len() == 1 {
            "commit"
        } else {
            "commits"
        },
        files.len(),
        if files.len() == 1 { "file" } else { "files" }
    )));
    children.push(Node::Section {
        key: "new-pull-commits".into(),
        title: "Commits".into(),
        subtitle: Some(commits.len().to_string()),
        open: false,
        children: vec![commit_table(commits, now)],
    });
    children.push(Node::Section {
        key: "new-pull-files".into(),
        title: "Files changed".into(),
        subtitle: Some(files.len().to_string()),
        open: false,
        children: files
            .iter()
            .map(|file| {
                ui::row(vec![
                    ui::text(text(file, "/filename")),
                    ui::muted(format!(
                        "{}, +{} −{}",
                        text(file, "/status"),
                        file.get("additions").and_then(Value::as_u64).unwrap_or(0),
                        file.get("deletions").and_then(Value::as_u64).unwrap_or(0)
                    )),
                ])
            })
            .collect(),
    });
    if !text(&draft, "/body").is_empty() {
        children.push(ui::notice("The description is a draft written with AI. Read it and change what it got wrong before opening the pull request.", "info"));
    }
    children.push(Node::Form {
        fields: vec![Field::new(FieldKind::Text, "guide", "Write with AI")
            .placeholder("Anything it should say, such as why the change was needed")
            .help("Sends the commits and the diff to your AI. It writes a title and description here for you to change.")],
        submit: Action::new("pr.ai", "Write with AI")
            .icon("sparkles")
            .param("repo", slug.text())
            .param("into", target.text())
            .param("branch", branch.clone())
            .param("base", base.clone()),
        cancel: None,
        buttons: if draft.is_null() {
            Vec::new()
        } else {
            vec![ui::button(
                Action::new("pr.discard", "Clear the draft")
                    .param("repo", slug.text())
                    .param("into", target.text())
                    .param("branch", branch.clone())
                    .confirm("Clear the title and description written with AI?"),
                "secondary",
            )]
        },
        children: Vec::new(),
        inline: true,
        changed: None,
    });
    children.push(ui::form(
        vec![
            Field::new(FieldKind::Text, "title", "Title")
                .value(title)
                .required(),
            comment_field(&slug, "Description", &body),
            Field::new(FieldKind::Text, "base", "Merge into")
                .value(base)
                .required(),
            Field::new(FieldKind::Checkbox, "draft", "Open as a draft").value(false),
        ],
        Action::new("pr.create", "Open pull request")
            .icon("code-pull-request")
            .param("repo", slug.text())
            .param("into", target.text())
            .param("branch", branch.clone())
            .confirm(format!(
                "Open a pull request from {} in {} on GitHub?",
                head_ref,
                target.text()
            )),
    ));
    Ok(ui::stack(children))
}

/// The title and description a pull request of `commits` from `branch` starts with: a single commit's message, or
/// a title from the branch's name.
fn defaults(commits: &[Value], branch: &str) -> (String, String) {
    if commits.len() != 1 {
        return (title_from_branch(branch), String::new());
    }
    let message = text(&commits[0], "/commit/message");
    let title = message.lines().next().unwrap_or("").trim().to_string();
    let body = message
        .split_once("\n\n")
        .map(|(_, rest)| rest.trim().to_string())
        .unwrap_or_default();
    (title, body)
}

/// Opens a pull request from a repo's branch, for Git Across Repos (the `pullRequests` contribution): in the
/// repository the New pull request page opens it in by default (a fork's parent, or `upstream`), into `base` or that
/// repository's default branch, titled as that page would be when no title is given. The one already open for the
/// branch is answered instead, and a branch GitHub doesn't have, or with nothing to merge, is a sentence saying so.
pub fn open(github: &GitHub, request: &OpenPullRequest) -> Result<OpenedPull> {
    let branch = request.branch.trim();
    if !valid_branch(branch) {
        return Err(Error::new(
            "Check out a branch to open a pull request from it.",
        ));
    }
    let context = repo::context_of_folder(github.host, &request.repo)?;
    let route = route(github, &context, "")?;
    let target = route.target.clone();
    let base = match request
        .base
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
    {
        Some(base) => base.to_string(),
        None => cache::repo_info(github, &target)?.default_branch,
    };
    if !valid_branch(&base) {
        return Err(Error(format!("{} is not a branch name.", base)));
    }
    if branch == base && target == route.head {
        return Err(Error(format!(
            "{} is the branch it would merge into. Check out a branch with your change first.",
            branch
        )));
    }
    let open = github.get(&target.api(&format!(
        "pulls?head={}&state=open&per_page=1",
        encode(&format!("{}:{}", route.head.owner, branch))
    )))?;
    if let Some(existing) = list(&open, "").first() {
        return Ok(OpenedPull {
            number: text(existing, "/number"),
            title: text(existing, "/title"),
            url: text(existing, "/html_url"),
            existing: true,
        });
    }
    let compare = match github.get(&target.api(&format!(
        "compare/{}...{}",
        encode(&base),
        route.compare_head(branch)
    ))) {
        Ok(compare) => compare,
        Err(error)
            if crate::client::problem(&error) == crate::client::Problem::Settings
                && error.0.starts_with(crate::client::NOT_FOUND) =>
        {
            return Err(Error(format!(
                "GitHub doesn't have {} yet. Push it first.",
                branch
            )));
        }
        Err(error) => return Err(error),
    };
    let commits = list(&compare, "/commits");
    if commits.is_empty() {
        return Err(Error(format!(
            "{} has no commits that {} doesn't. Commit and push your change first.",
            branch, base
        )));
    }
    let (default_title, default_body) = defaults(commits, branch);
    let title = Some(request.title.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or(default_title);
    let body = if request.body.trim().is_empty() {
        default_body
    } else {
        request.body.clone()
    };
    let head_ref = route.head_ref(branch);
    let created = github.post(
        &target.api("pulls"),
        &json!({ "title": title, "head": head_ref, "base": base, "body": body, "draft": request.draft }),
    )?;
    github
        .host
        .store_set(&draft_key(&target, &head_ref), None)?;
    Ok(OpenedPull {
        number: text(&created, "/number"),
        title: Some(text(&created, "/title"))
            .filter(|t| !t.is_empty())
            .unwrap_or(title),
        url: text(&created, "/html_url"),
        existing: false,
    })
}

const AI_INSTRUCTIONS: &str = "Write a pull request title and description for the changes below, from their commits and \
diff. Answer with the title alone on the first line, a blank line, then the description in GitHub markdown: what changed \
and why, in a few short paragraphs or a list, and anything a reviewer should check. Don't invent what the changes don't \
show.";

/// The text sent to the AI for a pull request: its branches, commits, and each file's diff, cut to fit.
pub fn ai_text(branch: &str, base: &str, compare: &Value, guide: &str) -> String {
    let mut out = format!("Branch {} into {}.\n", branch, base);
    if !guide.is_empty() {
        out.push_str(&format!("The author says: {}\n", guide));
    }
    out.push_str("\nCommits:\n");
    for commit in list(compare, "/commits") {
        out.push_str(&format!(
            "- {}\n",
            text(commit, "/commit/message").replace('\n', "\n  ")
        ));
    }
    out.push_str("\nDiff:\n");
    for file in list(compare, "/files") {
        let patch = text(file, "/patch");
        out.push_str(&format!(
            "--- {} ({})\n{}\n",
            text(file, "/filename"),
            text(file, "/status"),
            cut(&patch, 20_000)
        ));
        if out.len() > 120_000 {
            out.push_str("\n(The rest of the diff was left out.)\n");
            break;
        }
    }
    out
}

/// A draft's title and description, from what the AI wrote.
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
    (title, rest.trim().to_string())
}

fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 250
        && !branch.contains("..")
        && !branch.starts_with(['-', '/'])
        && branch
            .chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && !"~^:?*[\\".contains(c))
}

/// The route an action names with `repo` and `into`, refusing a target the repository can't open one in.
fn chosen_route(github: &GitHub, p: &Map<String, Value>) -> Result<Route> {
    let context = repo::context(github.host, p)?;
    let into = param(p, "into");
    let route = route(github, &context, &into)?;
    if !into.is_empty() && route.target.text() != into {
        return Err(Error(format!(
            "A pull request from here can't be opened in {}.",
            into
        )));
    }
    Ok(route)
}

pub fn action(github: &GitHub, request: &ActionRequest) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let slug = || -> Result<Slug> { Ok(repo::context(github.host, p)?.slug().clone()) };
    let result = match request.action.as_str() {
        "pulls.show" => {
            let show = form(request, "show");
            ActionResult::navigate(
                "pulls",
                params(&[
                    ("repo", &slug()?.text()),
                    ("show", if show == "open" { "" } else { &show }),
                ]),
            )
        }
        "pr.refresh" => ActionResult::refresh(),
        "pr.review" => {
            let (slug, n) = (slug()?, pull_number(p)?);
            let event = form(request, "event");
            if !["COMMENT", "APPROVE", "REQUEST_CHANGES"].contains(&event.as_str()) {
                return Ok(Some(ActionResult::default().with_message(
                    "Choose Comment, Approve, or Request changes.",
                    "warning",
                )));
            }
            let body = form_raw(request, "body");
            if event != "APPROVE" && body.trim().is_empty() {
                return Ok(Some(ActionResult::default().with_message(
                    "Say what should change, or why, in the review.",
                    "warning",
                )));
            }
            github.post(
                &slug.api(&format!("pulls/{}/reviews", n)),
                &json!({ "event": event, "body": body }),
            )?;
            ActionResult::refresh().with_message(
                match event.as_str() {
                    "APPROVE" => format!("Approved #{}.", n),
                    "REQUEST_CHANGES" => format!("Asked for changes to #{}.", n),
                    _ => format!("Review of #{} sent.", n),
                },
                "success",
            )
        }
        "pr.merge" => {
            let (slug, n) = (slug()?, pull_number(p)?);
            let method = param(p, "method");
            if !["merge", "squash", "rebase"].contains(&method.as_str()) {
                return Err(Error::new("That is not a way to merge."));
            }
            let mut body = json!({ "merge_method": method });
            let sha = param(p, "sha");
            if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
                body["sha"] = json!(sha);
            }
            github.put(&slug.api(&format!("pulls/{}/merge", n)), &body)?;
            ActionResult::refresh().with_message(format!("Merged #{}.", n), "success")
        }
        "pr.target" => ActionResult::navigate(
            "new-pull",
            params(&[("repo", &slug()?.text()), ("into", &form(request, "into"))]),
        ),
        "pr.ai" => {
            let route = chosen_route(github, p)?;
            let (branch, base) = (param(p, "branch"), param(p, "base"));
            if !valid_branch(&branch) || !valid_branch(&base) {
                return Err(Error::new("That is not a branch name."));
            }
            let compare = github.get(&route.target.api(&format!(
                "compare/{}...{}",
                encode(&base),
                route.compare_head(&branch)
            )))?;
            let written = github.host.ai_write(
                AI_INSTRUCTIONS,
                &ai_text(&branch, &base, &compare, &form(request, "guide")),
            )?;
            let (title, body) = read_draft(&written);
            if title.is_empty() && body.is_empty() {
                return Ok(Some(ActionResult::default().with_message(
                    "The AI wrote nothing. Try again, or write it yourself.",
                    "warning",
                )));
            }
            github.host.store_set(
                &draft_key(&route.target, &route.head_ref(&branch)),
                Some(json!({ "title": title, "body": body })),
            )?;
            ActionResult::refresh().with_message(
                "The draft is in the form. Check it, then open the pull request.",
                "success",
            )
        }
        "pr.discard" => {
            let branch = param(p, "branch");
            if !valid_branch(&branch) {
                return Err(Error::new("That is not a branch name."));
            }
            let route = chosen_route(github, p)?;
            github
                .host
                .store_set(&draft_key(&route.target, &route.head_ref(&branch)), None)?;
            ActionResult::refresh().with_message("Cleared the draft.", "success")
        }
        "pr.create" => {
            let route = chosen_route(github, p)?;
            let slug = route.target.clone();
            let branch = param(p, "branch");
            let base = form(request, "base");
            let title = form(request, "title");
            if !valid_branch(&branch) || !valid_branch(&base) {
                return Ok(Some(ActionResult::default().with_message(
                    "Name the branch to merge into, such as main.",
                    "warning",
                )));
            }
            if title.is_empty() {
                return Ok(Some(
                    ActionResult::default()
                        .with_message("A pull request needs a title.", "warning"),
                ));
            }
            let created = github.post(
                &slug.api("pulls"),
                &json!({ "title": title, "head": route.head_ref(&branch), "base": base, "body": form_raw(request, "body"), "draft": form_bool(request, "draft") }),
            )?;
            github
                .host
                .store_set(&draft_key(&slug, &route.head_ref(&branch)), None)?;
            let n = text(&created, "/number");
            ActionResult::navigate("pull", params(&[("repo", &slug.text()), ("number", &n)]))
                .with_message(format!("Opened #{}.", n), "success")
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{FakeHost, act, action_named, render, shown};
    use crate::threads::tests::thread;

    pub fn connected() -> FakeHost {
        let host = crate::issues::tests::connected();
        host.answer("GET", "/repos/acme/app", 200, json!({ "default_branch": "main", "allow_merge_commit": false, "allow_squash_merge": true, "allow_rebase_merge": true }));
        host
    }

    fn listed(n: u64, checks: &str, decision: &str) -> Value {
        json!({ "number": n, "title": format!("Change {}", n), "isDraft": false, "updatedAt": "2026-11-11T15:00:00Z", "headRefName": "x",
            "mergeable": "MERGEABLE", "reviewDecision": decision, "author": { "login": "sam-lee" },
            "reviewRequests": { "nodes": [{ "requestedReviewer": { "__typename": "User", "login": "octo-dev" } }] },
            "latestReviews": { "nodes": [{ "author": { "login": "priya" }, "state": "APPROVED" }] },
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": checks } } }] } })
    }

    #[test]
    fn the_list_shows_reviewers_review_checks_and_mergeability() {
        let host = connected();
        host.answer_when("POST", "/graphql", "PullRequestList", 200, json!({ "data": { "search": {
            "issueCount": 30, "pageInfo": { "hasNextPage": true, "endCursor": "Y3Vyc29yOjI1" },
            "nodes": [listed(9, "FAILURE", "REVIEW_REQUIRED"), listed(8, "SUCCESS", "APPROVED")] } } }));
        let node = render(&host, "pulls", json!({ "show": "review" })).unwrap();
        let text = shown(&node);
        for expected in [
            "Change 9",
            "priya approved, octo-dev asked",
            "Checks failing",
            "Review required",
            "Can merge",
            "30 open",
        ] {
            assert!(text.contains(expected), "{} in {}", expected, text);
        }
        let sent = host.sent_body("POST", "/graphql").unwrap();
        assert_eq!(
            sent["variables"]["q"],
            "repo:acme/app is:pr is:open review-requested:@me sort:updated-desc"
        );
        assert_eq!(
            action_named(&node, "side")["params"],
            json!({ "to": "pull", "repo": "acme/app", "number": "9" })
        );
        let value = serde_json::to_value(&node).unwrap();
        let next = crate::tests::actions(&value)
            .into_iter()
            .find(|a| a["label"] == "Next page")
            .unwrap();
        assert_eq!(next["params"]["after"], "Y3Vyc29yOjI1");
        // A cursor from an address is checked before it is used.
        render(&host, "pulls", json!({ "after": "bad cursor\"" })).unwrap();
        assert_eq!(
            host.sent_body("POST", "/graphql").unwrap()["variables"]["after"],
            Value::Null
        );
    }

    #[test]
    fn an_empty_list_says_what_to_do() {
        let host = connected();
        host.answer_when("POST", "/graphql", "PullRequestList", 200, json!({ "data": { "search": { "issueCount": 0, "pageInfo": { "hasNextPage": false }, "nodes": [] } } }));
        assert!(
            shown(&render(&host, "pulls", json!({})).unwrap()).contains(
                "No pull requests are open. Open one from a branch with New pull request."
            )
        );
    }

    fn answer_pull(host: &FakeHost, mergeable: Value) {
        host.answer("GET", "/repos/acme/app/pulls/9", 200, json!({
            "number": 9, "title": "Fix the login timeout", "state": "open", "merged": false, "draft": false, "mergeable": mergeable,
            "mergeable_state": "clean", "body": "Raises the timeout.", "user": { "login": "sam-lee" }, "created_at": "2026-11-10T09:00:00Z",
            "html_url": "https://github.com/acme/app/pull/9", "head": { "ref": "12-fix-login", "sha": "a".repeat(40) },
            "base": { "ref": "main" }, "requested_reviewers": [{ "login": "octo-dev" }], "requested_teams": [], "changed_files": 1, "comments": 0
        }));
        host.answer("GET", &format!("/repos/acme/app/commits/{}/check-runs", "a".repeat(40)), 200, json!({ "check_runs": [
            { "name": "test", "status": "completed", "conclusion": "failure", "started_at": "2026-11-11T10:00:00Z", "completed_at": "2026-11-11T10:03:00Z" },
            { "name": "lint", "status": "completed", "conclusion": "success" }
        ] }));
        host.answer("GET", "/repos/acme/app/pulls/9/reviews", 200, json!([{ "user": { "login": "priya" }, "state": "CHANGES_REQUESTED", "body": "Needs a test.", "submitted_at": "2026-11-11T11:00:00Z" }]));
        host.answer("GET", "/repos/acme/app/pulls/9/commits", 200, json!([{ "sha": "abcdef1234", "commit": { "message": "Raise the timeout\n\nDetails", "author": { "name": "Sam", "date": "2026-11-10T09:00:00Z" } }, "author": { "login": "sam-lee" } }]));
        host.answer("GET", "/repos/acme/app/pulls/9/files", 200, json!([{ "filename": "src/login.rs", "status": "modified", "additions": 2, "deletions": 1,
            "patch": "@@ -10,4 +10,5 @@\n     let a = 1;\n-    let b = 2;\n+    let b = 3;\n+    let c = 4;\n     done();" }]));
        host.answer_when(
            "POST",
            "/graphql",
            "PullRequestThreads",
            200,
            json!({ "data": { "repository": { "pullRequest": { "reviewThreads": { "nodes": [
            thread("T1", "src/login.rs", Some(12), "RIGHT", false, &[(55, "priya", "Why 4?")])
        ] } } } } }),
        );
    }

    #[test]
    fn a_pull_request_shows_its_parts_and_offers_the_allowed_merges() {
        let host = connected();
        answer_pull(&host, json!(true));
        let node = render(&host, "pull", json!({ "number": "9" })).unwrap();
        let text = shown(&node);
        for expected in [
            "#9 Fix the login timeout",
            "sam-lee wants to merge 12-fix-login into main",
            "Raises the timeout.",
            "1 passing, 1 failing, 2 in all",
            "Changes requested",
            "Needs a test.",
            "Waiting for octo-dev.",
            "Raise the timeout",
            "src/login.rs",
            "Why 4?",
            "1 thread open",
            "Comments (0)",
        ] {
            assert!(text.contains(expected), "{} in {}", expected, text);
        }
        let merges: Vec<Value> = crate::tests::actions(&serde_json::to_value(&node).unwrap())
            .into_iter()
            .filter(|a| a["id"] == "pr.merge")
            .collect();
        let methods: Vec<&str> = merges
            .iter()
            .map(|m| m["params"]["method"].as_str().unwrap())
            .collect();
        assert_eq!(methods, vec!["squash", "rebase"]);
        assert_eq!(merges[0]["confirm"], "Squash and merge #9 into main?");
        assert_eq!(
            action_named(&node, "pr.review")["confirm"],
            "Submit your review of #9 on GitHub?"
        );
        // The thread sits right after the line it is on, inside the diff.
        let diff_then_thread = text.find("let c = 4;").unwrap() < text.find("Why 4?").unwrap()
            && text.find("Why 4?").unwrap() < text.find("done();").unwrap();
        assert!(diff_then_thread, "{}", text);
    }

    #[test]
    fn conflicts_and_drafts_offer_no_merge() {
        let host = connected();
        answer_pull(&host, json!(false));
        let node = render(&host, "pull", json!({ "number": "9" })).unwrap();
        assert!(shown(&node).contains("This branch has conflicts with main."));
        assert!(!shown(&node).contains("pr.merge"));
    }

    #[test]
    fn reviews_and_merges_send_their_requests() {
        let host = connected();
        host.answer("POST", "/repos/acme/app/pulls/9/reviews", 200, json!({}));
        host.answer(
            "PUT",
            "/repos/acme/app/pulls/9/merge",
            200,
            json!({ "merged": true }),
        );
        let approved = act(
            &host,
            "pull",
            "pr.review",
            json!({ "repo": "acme/app", "number": "9" }),
            json!({ "event": "APPROVE", "body": "" }),
        )
        .unwrap();
        assert_eq!(approved.message.unwrap().text, "Approved #9.");
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls/9/reviews")
                .unwrap(),
            json!({ "event": "APPROVE", "body": "" })
        );
        let empty = act(
            &host,
            "pull",
            "pr.review",
            json!({ "repo": "acme/app", "number": "9" }),
            json!({ "event": "REQUEST_CHANGES", "body": "" }),
        )
        .unwrap();
        assert_eq!(empty.message.unwrap().theme, "warning");
        let sha = "b".repeat(40);
        act(
            &host,
            "pull",
            "pr.merge",
            json!({ "repo": "acme/app", "number": "9", "method": "squash", "sha": sha }),
            json!({}),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("PUT", "/repos/acme/app/pulls/9/merge")
                .unwrap(),
            json!({ "merge_method": "squash", "sha": sha })
        );
        assert!(
            act(
                &host,
                "pull",
                "pr.merge",
                json!({ "repo": "acme/app", "number": "9", "method": "force" }),
                json!({})
            )
            .is_err()
        );
    }

    fn answer_compare(host: &FakeHost) {
        host.answer("GET", "/repos/acme/app/pulls", 200, json!([]));
        host.answer("GET", "/repos/acme/app/compare/main...12-fix-login", 200, json!({
            "commits": [
                { "sha": "1111111", "commit": { "message": "Raise the timeout", "author": { "date": "2026-11-11T10:00:00Z" } }, "author": { "login": "octo-dev" } },
                { "sha": "2222222", "commit": { "message": "Add a test", "author": { "date": "2026-11-11T11:00:00Z" } }, "author": { "login": "octo-dev" } }
            ],
            "files": [{ "filename": "src/login.rs", "status": "modified", "additions": 2, "deletions": 1, "patch": "@@ -1 +1 @@\n-a\n+b" }]
        }));
    }

    #[test]
    fn a_new_pull_request_comes_from_the_current_branch() {
        let host = connected();
        *host.branch.borrow_mut() = Some("12-fix-login".into());
        answer_compare(&host);
        let node = render(&host, "new-pull", json!({})).unwrap();
        let text = shown(&node);
        assert!(
            text.contains("From 12-fix-login into main: 2 commits, 1 file changed."),
            "{}",
            text
        );
        assert!(
            text.contains("\"value\":\"Fix login\""),
            "the title comes from the branch: {}",
            text
        );
        assert!(
            host.sent_paths().contains(
                &"GET /repos/acme/app/pulls?head=acme%3A12-fix-login&state=open&per_page=1"
                    .to_string()
            ),
            "{:?}",
            host.sent_paths()
        );
        let create = action_named(&node, "pr.create");
        assert_eq!(
            create["confirm"],
            "Open a pull request from 12-fix-login in acme/app on GitHub?"
        );
        host.answer(
            "POST",
            "/repos/acme/app/pulls",
            201,
            json!({ "number": 15 }),
        );
        let opened = act(
            &host,
            "new-pull",
            "pr.create",
            json!({ "repo": "acme/app", "branch": "12-fix-login" }),
            json!({
                "title": "Fix login", "body": "Why", "base": "main", "draft": true
            }),
        )
        .unwrap();
        assert_eq!(opened.message.unwrap().text, "Opened #15.");
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls").unwrap(),
            json!({ "title": "Fix login", "head": "12-fix-login", "base": "main", "body": "Why", "draft": true })
        );
    }

    #[test]
    fn write_with_ai_fills_the_form_and_never_opens_it() {
        let host = connected();
        *host.branch.borrow_mut() = Some("12-fix-login".into());
        answer_compare(&host);
        *host.ai.borrow_mut() =
            Some("# Raise the login timeout\n\nSlow networks timed out.\n\n- Adds a test".into());
        let written = act(
            &host,
            "new-pull",
            "pr.ai",
            json!({ "repo": "acme/app", "branch": "12-fix-login", "base": "main" }),
            json!({ "guide": "Users on trains" }),
        )
        .unwrap();
        assert!(written.refresh);
        assert!(written.navigate.is_none());
        let (instructions, sent) = host.ai_asked.borrow()[0].clone();
        assert!(instructions.contains("pull request title and description"));
        for expected in [
            "Branch 12-fix-login into main.",
            "The author says: Users on trains",
            "- Raise the timeout",
            "--- src/login.rs (modified)",
            "+b",
        ] {
            assert!(sent.contains(expected), "{} in {}", expected, sent);
        }
        assert!(
            !host
                .sent_paths()
                .iter()
                .any(|p| p.starts_with("POST /repos/acme/app/pulls")),
            "nothing is opened on its own"
        );
        let text = shown(&render(&host, "new-pull", json!({})).unwrap());
        assert!(
            text.contains("Raise the login timeout") && text.contains("Slow networks timed out."),
            "{}",
            text
        );
        assert!(text.contains("written with AI"), "{}", text);
        let discard = action_named(&render(&host, "new-pull", json!({})).unwrap(), "pr.discard");
        assert!(discard["confirm"].as_str().is_some());
        act(
            &host,
            "new-pull",
            "pr.discard",
            discard["params"].clone(),
            json!({}),
        )
        .unwrap();
        assert!(!shown(&render(&host, "new-pull", json!({})).unwrap()).contains("written with AI"));
        // With AI off, the error says where to turn it on.
        *host.ai.borrow_mut() = None;
        assert!(
            act(
                &host,
                "new-pull",
                "pr.ai",
                json!({ "repo": "acme/app", "branch": "12-fix-login", "base": "main" }),
                json!({})
            )
            .unwrap_err()
            .0
            .contains("AI settings")
        );
    }

    #[test]
    fn a_new_pull_request_explains_when_it_cant_be_opened() {
        let host = connected();
        assert!(
            shown(&render(&host, "new-pull", json!({})).unwrap())
                .contains("main is the branch it would merge into.")
        );
        *host.branch.borrow_mut() = None;
        host.remotes.borrow_mut().as_mut().unwrap()[0].branch = None;
        assert!(
            shown(&render(&host, "new-pull", json!({})).unwrap()).contains("Check out a branch")
        );
        *host.branch.borrow_mut() = Some("7-docs".into());
        host.answer(
            "GET",
            "/repos/acme/app/pulls",
            200,
            json!([{ "number": 3, "title": "Docs" }]),
        );
        assert!(
            shown(&render(&host, "new-pull", json!({})).unwrap())
                .contains("#3 is already open for 7-docs.")
        );
        host.answer("GET", "/repos/acme/app/pulls", 200, json!([]));
        host.answer(
            "GET",
            "/repos/acme/app/compare/main...7-docs",
            404,
            json!({ "message": "Not Found" }),
        );
        assert!(
            shown(&render(&host, "new-pull", json!({})).unwrap())
                .contains("GitHub doesn't have 7-docs yet.")
        );
    }

    fn open_request(branch: &str) -> OpenPullRequest {
        OpenPullRequest {
            repo: String::new(),
            branch: branch.into(),
            ..Default::default()
        }
    }

    /// Git Across Repos opens one from the branch it names, titled as the page would title it when no title is
    /// given, and answers the one already open rather than opening another.
    #[test]
    fn a_pull_request_opens_from_a_named_branch_without_its_page() {
        let host = connected();
        answer_compare(&host);
        host.answer(
            "POST",
            "/repos/acme/app/pulls",
            201,
            json!({ "number": 15, "title": "Fix login", "html_url": "https://github.com/acme/app/pull/15" }),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let mut request = open_request("12-fix-login");
        request.draft = true;
        let opened = open(&github, &request).unwrap();
        assert_eq!(
            opened,
            OpenedPull {
                number: "15".into(),
                title: "Fix login".into(),
                url: "https://github.com/acme/app/pull/15".into(),
                existing: false
            }
        );
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls").unwrap(),
            json!({ "title": "Fix login", "head": "12-fix-login", "base": "main", "body": "", "draft": true })
        );
        // A title and base named are used as given
        request.title = "Raise the login timeout".into();
        request.body = "Why".into();
        request.base = Some("release".into());
        host.answer(
            "GET",
            "/repos/acme/app/compare/release...12-fix-login",
            200,
            json!({ "commits": [{ "commit": { "message": "x" } }] }),
        );
        open(&github, &request).unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls").unwrap(),
            json!({ "title": "Raise the login timeout", "head": "12-fix-login", "base": "release", "body": "Why", "draft": true })
        );
        host.answer(
            "GET",
            "/repos/acme/app/pulls",
            200,
            json!([{ "number": 3, "title": "Docs", "html_url": "https://github.com/acme/app/pull/3" }]),
        );
        let posts = host
            .sent_paths()
            .iter()
            .filter(|p| p.starts_with("POST"))
            .count();
        let existing = open(&github, &open_request("12-fix-login")).unwrap();
        assert_eq!((existing.number.as_str(), existing.existing), ("3", true));
        assert_eq!(
            host.sent_paths()
                .iter()
                .filter(|p| p.starts_with("POST"))
                .count(),
            posts
        );
    }

    /// Each reason one can't be opened is a sentence, and nothing is sent to open it.
    #[test]
    fn a_pull_request_that_cant_open_from_a_named_branch_says_why() {
        let host = connected();
        let github = GitHub::connect(&host).unwrap().unwrap();
        let why = |branch: &str| open(&github, &open_request(branch)).unwrap_err().0;
        assert!(why("").contains("Check out a branch"));
        assert!(why("main").contains("main is the branch it would merge into"));
        host.answer("GET", "/repos/acme/app/pulls", 200, json!([]));
        host.answer(
            "GET",
            "/repos/acme/app/compare/main...7-docs",
            404,
            json!({ "message": "Not Found" }),
        );
        assert!(why("7-docs").contains("GitHub doesn't have 7-docs yet."));
        host.answer(
            "GET",
            "/repos/acme/app/compare/main...7-docs",
            200,
            json!({ "commits": [] }),
        );
        assert!(why("7-docs").contains("7-docs has no commits that main doesn't."));
        let mut other = open_request("7-docs");
        other.repo = "lib".into();
        assert!(
            open(&github, &other)
                .unwrap_err()
                .0
                .contains("The repo lib has no remote on github.com.")
        );
        assert!(!host.sent_paths().iter().any(|p| p.starts_with("POST")));
    }

    /// From a fork, it opens in the parent with an owner head, as the page does.
    #[test]
    fn a_fork_opens_a_named_branchs_pull_request_in_its_parent() {
        let host = forked();
        host.answer(
            "GET",
            "/repos/acme/app",
            200,
            json!({ "default_branch": "main" }),
        );
        host.answer("GET", "/repos/acme/app/pulls", 200, json!([]));
        host.answer("GET", "/repos/acme/app/compare/main...me:12-fix-login", 200, json!({
            "commits": [{ "sha": "1111111", "commit": { "message": "Raise the timeout\n\nSlow networks." } }]
        }));
        host.answer(
            "POST",
            "/repos/acme/app/pulls",
            201,
            json!({ "number": 4, "html_url": "https://github.com/acme/app/pull/4" }),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let opened = open(&github, &open_request("12-fix-login")).unwrap();
        assert_eq!(
            (opened.number.as_str(), opened.title.as_str()),
            ("4", "Raise the timeout")
        );
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls").unwrap(),
            json!({ "title": "Raise the timeout", "head": "me:12-fix-login", "base": "main", "body": "Slow networks.", "draft": false })
        );
    }

    #[test]
    fn drafts_read_a_title_then_a_description() {
        assert_eq!(
            read_draft("Title: **Fix it**\n\nBody here."),
            ("Fix it".into(), "Body here.".into())
        );
        assert_eq!(
            title_from_branch("feature/12-fix-the-login"),
            "Fix the login"
        );
        assert!(!valid_branch("a b") && !valid_branch("x..y") && valid_branch("feature/12-x"));
    }

    /// A project whose `origin` is me/app, forked from acme/app, which is also its `upstream`.
    fn forked() -> FakeHost {
        let host = connected();
        *host.remotes.borrow_mut() = Some(vec![taskproxy_plugin_sdk::GitRepo {
            repo: String::new(),
            selected: true,
            branch: Some("12-fix-login".into()),
            remotes: vec![taskproxy_plugin_sdk::GitRemote {
                name: "origin".into(),
                url: "git@github.com:me/app.git".into(),
            }],
        }]);
        *host.branch.borrow_mut() = Some("12-fix-login".into());
        host.answer("GET", "/repos/me/app", 200, json!({ "default_branch": "main", "fork": true, "parent": { "full_name": "acme/app" } }));
        host
    }

    #[test]
    fn a_fork_opens_its_pull_request_in_its_parent_with_an_owner_head() {
        let host = forked();
        host.answer("GET", "/repos/acme/app/pulls", 200, json!([]));
        host.answer("GET", "/repos/acme/app/compare/main...me:12-fix-login", 200, json!({
            "commits": [{ "sha": "1111111", "commit": { "message": "Raise the timeout", "author": { "date": "2026-11-11T10:00:00Z" } } }],
            "files": []
        }));
        let node = render(&host, "new-pull", json!({})).unwrap();
        let text = shown(&node);
        assert!(
            text.contains("From me:12-fix-login into acme:main"),
            "{}",
            text
        );
        assert!(
            text.contains("me/app (this repository)"),
            "the target can be changed: {}",
            text
        );
        assert!(
            host.sent_paths().contains(
                &"GET /repos/acme/app/pulls?head=me%3A12-fix-login&state=open&per_page=1"
                    .to_string()
            ),
            "{:?}",
            host.sent_paths()
        );
        let create = action_named(&node, "pr.create");
        assert_eq!(create["params"]["into"], "acme/app");
        host.answer(
            "POST",
            "/repos/acme/app/pulls",
            201,
            json!({ "number": 40 }),
        );
        let opened = act(
            &host,
            "new-pull",
            "pr.create",
            create["params"].clone(),
            json!({ "title": "Fix login", "body": "", "base": "main" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/pulls").unwrap()["head"],
            "me:12-fix-login"
        );
        // The parent is one of the project's repositories now, so its pull request opens.
        assert_eq!(opened.navigate.unwrap().params["repo"], "acme/app");
        assert!(crate::repo::context(&host, &params(&[("repo", "acme/app")])).is_ok());
        // A target it can't open one in is refused.
        let mut elsewhere = create["params"].clone();
        elsewhere["into"] = json!("other/app");
        assert!(
            act(
                &host,
                "new-pull",
                "pr.create",
                elsewhere,
                json!({ "title": "x", "base": "main" })
            )
            .is_err()
        );
        // Choosing the fork itself opens it there, with a plain head.
        host.answer("GET", "/repos/me/app/pulls", 200, json!([]));
        host.answer(
            "GET",
            "/repos/me/app/compare/main...12-fix-login",
            200,
            json!({ "commits": [{ "sha": "1", "commit": { "message": "x" } }], "files": [] }),
        );
        let own = shown(&render(&host, "new-pull", json!({ "into": "me/app" })).unwrap());
        assert!(own.contains("From 12-fix-login into main"), "{}", own);
        let chosen = act(
            &host,
            "new-pull",
            "pr.target",
            json!({ "repo": "me/app" }),
            json!({ "into": "me/app" }),
        )
        .unwrap();
        assert_eq!(chosen.navigate.unwrap().params["into"], "me/app");
    }

    #[test]
    fn an_upstream_remote_is_the_default_target_of_a_clone_that_isnt_a_fork() {
        let host = connected();
        host.remotes.borrow_mut().as_mut().unwrap()[0].remotes.push(
            taskproxy_plugin_sdk::GitRemote {
                name: "upstream".into(),
                url: "https://github.com/acme/core.git".into(),
            },
        );
        let context = repo::context(&host, &Map::new()).unwrap();
        let github = GitHub::connect(&host).unwrap().unwrap();
        let route = route(&github, &context, "").unwrap();
        assert_eq!(route.target.text(), "acme/core");
        assert_eq!(route.head_ref("x"), "acme:x");
        assert_eq!(route.targets.len(), 2);
    }

    #[test]
    fn the_branch_card_of_a_fork_finds_its_pull_request_in_the_parent() {
        let host = forked();
        host.answer_when("POST", "/graphql", "\"owner\":\"acme\"", 200, json!({ "data": { "repository": { "pullRequests": { "nodes": [
            { "number": 7, "title": "Another fork's branch", "state": "OPEN", "headRepositoryOwner": { "login": "stranger" } },
            { "number": 40, "title": "Fix login", "state": "OPEN", "headRepositoryOwner": { "login": "me" } }
        ] } } } }));
        host.answer(
            "GET",
            "/repos/acme/app/issues/12",
            200,
            json!({ "number": 12, "title": "Login times out", "state": "open" }),
        );
        let card = taskproxy_plugin_sdk::Plugin::branch_info(
            &crate::GitHubPlugin,
            &host,
            taskproxy_plugin_sdk::BranchInfoRequest {
                branch: "12-fix-login".into(),
            },
        )
        .unwrap()
        .unwrap();
        let value = serde_json::to_value(&card).unwrap();
        let text = shown(&value);
        assert!(
            text.contains("#40 Fix login") && !text.contains("Another fork"),
            "{}",
            text
        );
        let links = crate::tests::actions(&value);
        assert!(
            links
                .iter()
                .any(|a| a["params"]["to"] == "pull" && a["params"]["repo"] == "acme/app")
        );
        assert!(links.iter().any(|a| a["host"]["text"] == "Fixes #12"));
    }

    #[test]
    fn files_changed_page_past_a_hundred() {
        let host = connected();
        answer_pull(&host, json!(true));
        let mut pull: Value = serde_json::from_str(&{
            let github = GitHub::connect(&host).unwrap().unwrap();
            github.get("repos/acme/app/pulls/9").unwrap().to_string()
        })
        .unwrap();
        pull["changed_files"] = json!(150);
        host.answer("GET", "/repos/acme/app/pulls/9", 200, pull);
        let node = render(&host, "pull", json!({ "number": "9" })).unwrap();
        assert!(shown(&node).contains("Files 1 to 100"));
        let more = crate::tests::actions(&serde_json::to_value(&node).unwrap())
            .into_iter()
            .find(|a| a["label"] == "More files")
            .unwrap();
        assert_eq!(more["params"]["files"], "2");
        let second = shown(&render(&host, "pull", more["params"].clone()).unwrap());
        assert!(
            second.contains("Files 101 to 150") && second.contains("Previous files"),
            "{}",
            second
        );
        assert!(
            host.sent_paths()
                .contains(&"GET /repos/acme/app/pulls/9/files?per_page=100&page=2".to_string())
        );
    }
}
