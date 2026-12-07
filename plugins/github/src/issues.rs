//! Issues: My issues and All issues with filters and saved searches, labels, assignees, milestone, and state
//! changed in place, one issue with its comments, a branch and a `Fixes` line for it, and New issue, which can
//! start from text selected in Task Proxy, such as a failed run's output.
use crate::cache;
use crate::client::GitHub;
use crate::repo::{self, Context, Slug};
use crate::util::{
    branch_name, fence, form, form_list, form_raw, list, number, param, params, text, when,
};
use crate::{go_to, open_on_github, side};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Column, Field, FieldKind, Node, TableRow};
use taskproxy_plugin_sdk::{
    ActionRequest, ActionResult, Error, HostAction, Map, Result, Value, json,
};

pub const PER_PAGE: u64 = 30;
const SAVE_PANEL: &str = "issues-save";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum List {
    /// Assigned to you.
    Mine,
    All,
}

impl List {
    fn page(self) -> &'static str {
        match self {
            List::Mine => "issues",
            List::All => "all-issues",
        }
    }

    fn of(page: &str) -> List {
        if page == "issues" {
            List::Mine
        } else {
            List::All
        }
    }
}

/// What a list shows: its filters, text to search for, and page. Kept in the page's params.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// `open`, `closed`, or `all`.
    pub state: String,
    pub labels: Vec<String>,
    /// A login, `none` for nobody, or `""` for anyone.
    pub assignee: String,
    /// A milestone's number, `none`, or `""` for any.
    pub milestone: String,
    pub text: String,
    pub page: u64,
}

impl Query {
    pub fn from_params(page_params: &Map<String, Value>) -> Query {
        let state = match param(page_params, "state").as_str() {
            "closed" => "closed",
            "all" => "all",
            _ => "open",
        };
        let labels = match page_params.get("labels") {
            Some(Value::Array(list)) => list
                .iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect(),
            _ => param(page_params, "labels")
                .split(',')
                .map(|label| label.trim().to_string())
                .filter(|label| !label.is_empty())
                .collect(),
        };
        let assignee = param(page_params, "assignee");
        let assignee = if assignee == "none" || valid_login(&assignee) {
            assignee
        } else {
            String::new()
        };
        let milestone = param(page_params, "milestone");
        let milestone = if milestone == "none" || number(&milestone).is_some() {
            milestone
        } else {
            String::new()
        };
        Query {
            state: state.into(),
            labels,
            assignee,
            milestone,
            text: param(page_params, "q"),
            page: number(&param(page_params, "page")).unwrap_or(1),
        }
    }

    /// The page's params for this query, leaving out what is as it starts.
    pub fn to_params(&self, slug: &Slug) -> Map<String, Value> {
        let page = if self.page > 1 {
            self.page.to_string()
        } else {
            String::new()
        };
        let state = if self.state == "open" {
            ""
        } else {
            self.state.as_str()
        };
        params(&[
            ("repo", &slug.text()),
            ("state", state),
            ("labels", &self.labels.join(",")),
            ("assignee", &self.assignee),
            ("milestone", &self.milestone),
            ("q", &self.text),
            ("page", &page),
        ])
    }

    /// The issues list's path, for a query without text.
    pub fn list_path(&self, slug: &Slug) -> String {
        let mut query = vec![format!("state={}", self.state)];
        if !self.labels.is_empty() {
            query.push(format!(
                "labels={}",
                self.labels
                    .iter()
                    .map(|label| crate::util::encode(label))
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
        if !self.assignee.is_empty() {
            query.push(format!("assignee={}", crate::util::encode(&self.assignee)));
        }
        if !self.milestone.is_empty() {
            query.push(format!("milestone={}", self.milestone));
        }
        query.push(format!(
            "sort=updated&direction=desc&per_page={}&page={}",
            PER_PAGE, self.page
        ));
        slug.api(&format!("issues?{}", query.join("&")))
    }

    /// The search API's path, for a query with text. A milestone is searched by its title.
    pub fn search_path(&self, slug: &Slug, milestone_title: Option<&str>) -> String {
        let mut terms = vec![format!("repo:{}", slug.text()), "is:issue".to_string()];
        match self.state.as_str() {
            "open" => terms.push("is:open".into()),
            "closed" => terms.push("is:closed".into()),
            _ => {}
        }
        for label in &self.labels {
            terms.push(format!("label:\"{}\"", label.replace('"', "")));
        }
        match self.assignee.as_str() {
            "" => {}
            "none" => terms.push("no:assignee".into()),
            login => terms.push(format!("assignee:{}", login)),
        }
        match (self.milestone.as_str(), milestone_title) {
            ("", _) => {}
            ("none", _) => terms.push("no:milestone".into()),
            (_, Some(title)) => terms.push(format!("milestone:\"{}\"", title.replace('"', ""))),
            _ => {}
        }
        terms.push(self.text.clone());
        format!(
            "search/issues?q={}&sort=updated&order=desc&per_page={}&page={}",
            crate::util::encode(&terms.join(" ")),
            PER_PAGE,
            self.page
        )
    }
}

/// A GitHub login: letters, digits, and inner dashes, up to 39, or a bot's `name[bot]`.
pub fn valid_login(login: &str) -> bool {
    let name = login.strip_suffix("[bot]").unwrap_or(login);
    (1..=39).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-')
}

/// The issue number from an action's or page's params.
fn issue_number(page_params: &Map<String, Value>) -> Result<u64> {
    let given = param(page_params, "number");
    number(&given).ok_or_else(|| Error(format!("'{}' is not an issue number.", given)))
}

fn names(value: &Value, pointer: &str, field: &str) -> Vec<String> {
    list(value, pointer)
        .iter()
        .map(|item| text(item, field))
        .filter(|name| !name.is_empty())
        .collect()
}

/// The labels, assignees, milestone, and state of an issue, each changed in place when clicked.
struct Pickers {
    labels: Node,
    assignees: Node,
    milestone: Node,
    state: Node,
}

fn pickers(slug: &Slug, issue: &Value) -> Pickers {
    let number = text(issue, "/number");
    let labels = names(issue, "/labels", "/name");
    let assignees = names(issue, "/assignees", "/login");
    let base = |id: &str, label: &str, current: &[String]| {
        Action::new(id, label)
            .param("repo", slug.text())
            .param("number", number.clone())
            .param("current", json!(current))
    };
    let joined = |list: &[String], none: &str| {
        if list.is_empty() {
            none.to_string()
        } else {
            list.join(", ")
        }
    };
    let milestone = text(issue, "/milestone/title");
    let closed = text(issue, "/state") == "closed";
    Pickers {
        labels: Node::Select {
            text: joined(&labels, "No labels"),
            theme: String::new(),
            options: base("issue.labels.options", "Labels", &labels),
            action: base("issue.labels.set", "Add or remove a label", &labels),
        },
        assignees: Node::Select {
            text: joined(&assignees, "Nobody"),
            theme: String::new(),
            options: base("issue.assignees.options", "Assignees", &assignees),
            action: base(
                "issue.assignees.set",
                "Assign or unassign someone",
                &assignees,
            ),
        },
        milestone: Node::Select {
            text: if milestone.is_empty() {
                "No milestone".into()
            } else {
                milestone
            },
            theme: String::new(),
            options: base("issue.milestone.options", "Milestone", &[]),
            action: base("issue.milestone.set", "Set the milestone", &[]),
        },
        state: Node::Select {
            text: state_text(issue),
            theme: if closed {
                "secondary".into()
            } else {
                "success".into()
            },
            options: base("issue.state.options", "State", &[]),
            action: base("issue.state.set", "Open or close the issue", &[]),
        },
    }
}

fn state_text(issue: &Value) -> String {
    match (
        text(issue, "/state").as_str(),
        text(issue, "/state_reason").as_str(),
    ) {
        ("closed", "not_planned") => "Closed as not planned".into(),
        ("closed", _) => "Closed".into(),
        _ => "Open".into(),
    }
}

/// My issues and All issues.
pub fn list_page(github: &GitHub, which: List, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let me = cache::me(github)?;
    let mut query = Query::from_params(page_params);
    if which == List::Mine {
        query.assignee = me.clone();
    }
    let milestones = cache::milestones(github, &slug)?;
    let now = github.host.now_ms()?;

    let (issues, more, total) = if query.text.is_empty() {
        let found = github.get(&query.list_path(&slug))?;
        let all = found.as_array().cloned().unwrap_or_default();
        let more = all.len() as u64 == PER_PAGE;
        // The issues list includes pull requests, which have their own page.
        let issues: Vec<Value> = all
            .into_iter()
            .filter(|issue| issue.get("pull_request").is_none())
            .collect();
        (issues, more, None)
    } else {
        let title = milestones
            .iter()
            .find(|(n, _)| n.to_string() == query.milestone)
            .map(|(_, title)| title.as_str());
        let found = github.get(&query.search_path(&slug, title))?;
        let total = found
            .get("total_count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let issues = list(&found, "/items").to_vec();
        (issues, query.page * PER_PAGE < total.min(1000), Some(total))
    };

    let mut children = Vec::new();
    if let Some(picker) = context.picker(which.page()) {
        children.push(picker);
    }
    children.push(filters(github, which, &slug, &query, &milestones, &me)?);
    children.push(saved_row(github, which, &slug)?);
    if issues.is_empty() {
        children.push(ui::empty(match (which, query.page > 1) {
            (_, true) => "No more issues match this search.".to_string(),
            (List::Mine, _) if query == Query { assignee: me.clone(), state: "open".into(), page: 1, ..Default::default() } => {
                format!("No open issues in {} are assigned to you. Try All issues.", slug.text())
            }
            _ => "No issues match this search. Change the filters, or clear them with the first link above.".to_string(),
        }));
    } else {
        let rows = issues
            .iter()
            .map(|issue| {
                let n = text(issue, "/number");
                let pickers = pickers(&slug, issue);
                let comments = issue.get("comments").and_then(Value::as_u64).unwrap_or(0);
                TableRow {
                    cells: vec![
                        ui::text(format!("#{}", n)),
                        Node::Clip {
                            text: text(issue, "/title"),
                            max: 70,
                            tip: 200,
                            action: None,
                            always: false,
                            muted: false,
                            theme: String::new(),
                        },
                        pickers.labels,
                        pickers.assignees,
                        pickers.milestone,
                        pickers.state,
                        ui::text(if comments == 0 {
                            String::new()
                        } else {
                            comments.to_string()
                        }),
                        ui::muted(when(&text(issue, "/updated_at"), now)),
                    ],
                    action: Some(side(
                        format!("Open #{}", n),
                        "issue",
                        &[("repo", &slug.text()), ("number", &n)],
                    )),
                    theme: String::new(),
                }
            })
            .collect();
        children.push(Node::Table {
            columns: [
                "#",
                "Title",
                "Labels",
                "Assignees",
                "Milestone",
                "State",
                "Comments",
                "Updated",
            ]
            .into_iter()
            .map(Column::from)
            .collect(),
            rows,
            angled: false,
        });
    }
    children.push(pager(which.page(), &slug, &query, more, total));
    Ok(ui::stack(children))
}

/// Previous and next page links, and where this page is.
fn pager(page: &str, slug: &Slug, query: &Query, more: bool, total: Option<u64>) -> Node {
    let mut links = Vec::new();
    let at = |n: u64| {
        let mut moved = query.clone();
        moved.page = n;
        let mut action = Action::new(
            "go",
            if n < query.page {
                "Previous page"
            } else {
                "Next page"
            },
        )
        .param("to", page);
        action.params.extend(moved.to_params(slug));
        action
    };
    if query.page > 1 {
        links.push(ui::link("Previous page", at(query.page - 1)));
    }
    links.push(ui::muted(match total {
        Some(total) => format!(
            "Page {} of {} ({} issues)",
            query.page,
            total.div_ceil(PER_PAGE).max(1),
            total
        ),
        None => format!("Page {}", query.page),
    }));
    if more {
        links.push(ui::link("Next page", at(query.page + 1)));
    }
    ui::row(links)
}

fn filters(
    github: &GitHub,
    which: List,
    slug: &Slug,
    query: &Query,
    milestones: &[(u64, String)],
    me: &str,
) -> Result<Node> {
    let labels: Vec<Choice> = cache::labels(github, slug)?
        .into_iter()
        .map(|(name, _)| Choice::new(name.clone(), name))
        .collect();
    let mut fields = vec![
        Field::new(FieldKind::Text, "q", "Search")
            .value(query.text.clone())
            .placeholder("Words in the title or description"),
        Field::new(FieldKind::Select, "state", "State")
            .options(vec![
                Choice::new("open", "Open"),
                Choice::new("closed", "Closed"),
                Choice::new("all", "Open and closed"),
            ])
            .value(query.state.clone()),
        Field::new(FieldKind::Multiselect, "labels", "Labels")
            .options(labels)
            .value(json!(query.labels)),
    ];
    if which == List::All {
        let mut people = vec![
            Choice::new("", "Anyone"),
            Choice::new("none", "Nobody"),
            Choice::new(me, format!("{} (you)", me)),
        ];
        people.extend(
            cache::people(github, slug)?
                .into_iter()
                .filter(|login| login != me)
                .map(|login| Choice::new(login.clone(), login)),
        );
        fields.push(
            Field::new(FieldKind::Select, "assignee", "Assignee")
                .options(people)
                .value(query.assignee.clone()),
        );
    }
    let mut milestone_choices = vec![Choice::new("", "Any"), Choice::new("none", "No milestone")];
    milestone_choices.extend(
        milestones
            .iter()
            .map(|(n, title)| Choice::new(n.to_string(), title.clone())),
    );
    fields.push(
        Field::new(FieldKind::Select, "milestone", "Milestone")
            .options(milestone_choices)
            .value(query.milestone.clone()),
    );
    let mut current = query.clone();
    current.page = 1;
    let mut save = Action::new("issues.save", "Save search").icon("save");
    save.params.extend(current.to_params(slug));
    Ok(Node::Form {
        fields,
        submit: Action::new("issues.search", "Refresh")
            .icon("refresh")
            .param("repo", slug.text()),
        cancel: None,
        buttons: vec![ui::toggle("Save search", SAVE_PANEL)],
        children: vec![ui::panel(
            SAVE_PANEL,
            false,
            vec![Node::Form {
                fields: vec![
                    Field::new(FieldKind::Text, "name", "Save this search as")
                        .placeholder("Bugs for the next release")
                        .required(),
                ],
                submit: save,
                cancel: None,
                buttons: Vec::new(),
                children: Vec::new(),
                inline: true,
                changed: None,
            }],
        )],
        inline: true,
        changed: Some(
            Action::new("issues.search", "Search")
                .icon("magnifying-glass")
                .param("repo", slug.text()),
        ),
    })
}

/// Saved searches, kept per list.
fn saved_key(which: List) -> String {
    format!("searches.{}", which.page())
}

fn saved(github: &GitHub, which: List) -> Result<Vec<(String, Map<String, Value>)>> {
    Ok(github
        .host
        .store_get(&saved_key(which))?
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|search| {
            Some((
                search.get("name")?.as_str()?.to_string(),
                search.get("params")?.as_object()?.clone(),
            ))
        })
        .collect())
}

fn save_searches(
    github: &GitHub,
    which: List,
    searches: &[(String, Map<String, Value>)],
) -> Result<()> {
    github.host.store_set(
        &saved_key(which),
        Some(Value::Array(
            searches
                .iter()
                .map(|(name, params)| json!({ "name": name, "params": params }))
                .collect(),
        )),
    )
}

fn saved_row(github: &GitHub, which: List, slug: &Slug) -> Result<Node> {
    let mut links = vec![ui::link(
        if which == List::Mine {
            "My open issues"
        } else {
            "All open issues"
        },
        go_to("Clear the search", which.page(), &[("repo", &slug.text())]),
    )];
    for (index, (name, _)) in saved(github, which)?.iter().enumerate() {
        links.push(ui::link(
            name.clone(),
            Action::new("issues.apply", name.clone())
                .param("index", index)
                .param("repo", slug.text()),
        ));
        links.push(ui::link(
            "✕",
            Action::new("issues.unsave", format!("Delete {}", name))
                .param("index", index)
                .confirm(format!("Delete the saved search '{}'?", name)),
        ));
    }
    Ok(ui::row(links))
}

/// One issue: its state, labels, assignees, and milestone changed in place, its description and comments, a branch
/// for it, and a `Fixes` line for the commit message.
pub fn page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let n = issue_number(page_params)?;
    let issue = github.get(&slug.api(&format!("issues/{}", n)))?;
    if issue.get("pull_request").is_some() {
        return Ok(ui::stack(vec![
            ui::notice(format!("#{} is a pull request.", n), "info"),
            ui::link(
                format!("Open pull request #{}", n),
                go_to(
                    format!("Open #{}", n),
                    "pull",
                    &[("repo", &slug.text()), ("number", &n.to_string())],
                ),
            ),
        ]));
    }
    let me = cache::me(github)?;
    let now = github.host.now_ms()?;
    let title = text(&issue, "/title");
    let pickers = pickers(&slug, &issue);
    let mut toolbar = Vec::new();
    if let Some(open) = open_on_github(&text(&issue, "/html_url")) {
        toolbar.push(open);
    }
    toolbar.push(ui::button(
        Action::new("issue.refresh", "Refresh").icon("refresh"),
        "",
    ));
    toolbar.push(fixes_button(&context, n));
    toolbar.push(ui::toggle("Edit", "issue-edit"));
    let mut children = vec![
        ui::row(vec![ui::heading(format!("#{} {}", n, title), 2)]),
        ui::toolbar(toolbar),
        ui::panel(
            "issue-edit",
            false,
            vec![ui::form(
                vec![
                    Field::new(FieldKind::Text, "title", "Title")
                        .value(title.clone())
                        .required(),
                    Field::new(FieldKind::Textarea, "body", "Description")
                        .value(text(&issue, "/body")),
                ],
                Action::new("issue.edit", "Save")
                    .param("repo", slug.text())
                    .param("number", n.to_string()),
            )],
        ),
        Node::Properties {
            items: vec![
                ui::property("State", pickers.state),
                ui::property("Labels", pickers.labels),
                ui::property("Assignees", pickers.assignees),
                ui::property("Milestone", pickers.milestone),
                ui::property(
                    "Opened",
                    ui::text(format!(
                        "{} by {}",
                        when(&text(&issue, "/created_at"), now),
                        text(&issue, "/user/login")
                    )),
                ),
            ],
        },
        branch_form(&context, n, &title),
    ];
    let body = text(&issue, "/body");
    children.push(if body.trim().is_empty() {
        ui::muted("No description.")
    } else {
        ui::markdown(body)
    });
    let total = issue.get("comments").and_then(Value::as_u64).unwrap_or(0);
    children.extend(comments(
        github,
        &slug,
        n,
        total,
        page_params,
        &me,
        "issue",
    )?);
    Ok(ui::stack(children))
}

/// The commit message line that closes the issue when the commit reaches the default branch. An issue of another
/// repository than the one the Git Controller commits to is named with its repository.
pub fn fixes_line(context: &Context, n: u64) -> String {
    let same = context
        .all
        .iter()
        .find(|found| found.selected)
        .is_none_or(|found| found.slug == *context.slug());
    if same {
        format!("Fixes #{}", n)
    } else {
        format!("Fixes {}#{}", context.slug().text(), n)
    }
}

pub fn fixes_button(context: &Context, n: u64) -> Node {
    fixes_button_for(&fixes_line(context, n))
}

/// A button that adds this line to the commit message.
pub fn fixes_button_for(line: &str) -> Node {
    ui::button(
        Action::host(
            line.to_string(),
            HostAction::GitCommitMessage {
                text: line.to_string(),
            },
        )
        .icon("code-commit"),
        "secondary",
    )
}

/// Creates a branch for the issue, such as `12-fix-the-login`, which the name box can change first.
fn branch_form(context: &Context, n: u64, title: &str) -> Node {
    let suggested = branch_name(n, title);
    let mut name = Field::new(FieldKind::Text, "name", "Branch name")
        .value(suggested.clone())
        .required();
    if !context.repo.selected {
        name = name.help("The branch is made in the repo selected in the Git Controller.");
    }
    Node::Form {
        fields: vec![name],
        submit: Action::host(
            "Create branch",
            HostAction::GitCreateBranch { name: suggested },
        )
        .icon("code-branch")
        .confirm("Create this branch from the current branch and switch to it?"),
        cancel: None,
        buttons: Vec::new(),
        children: Vec::new(),
        inline: true,
        changed: None,
    }
}

const COMMENTS_PER_PAGE: u64 = 50;

/// A comment box with `@` suggestions of the people in the repository.
pub fn comment_field(slug: &Slug, label: &str, value: &str) -> Field {
    Field::new(FieldKind::Textarea, "body", label)
        .value(value)
        .placeholder("Markdown. Type @ to mention someone.")
        .suggest(Action::new("people.suggest", "Mention someone").param("repo", slug.text()))
}

/// An issue's or pull request's comments, a page at a time, the newest page first, with Edit and Delete on your own,
/// then a box to add one. `page` is the page they are on, `issue` or `pull`.
pub fn comments(
    github: &GitHub,
    slug: &Slug,
    n: u64,
    total: u64,
    page_params: &Map<String, Value>,
    me: &str,
    page: &str,
) -> Result<Vec<Node>> {
    let now = github.host.now_ms()?;
    let pages = total.div_ceil(COMMENTS_PER_PAGE).max(1);
    let at = number(&param(page_params, "comments"))
        .unwrap_or(pages)
        .min(pages);
    let found = if total == 0 {
        Vec::new()
    } else {
        github
            .get(&slug.api(&format!(
                "issues/{}/comments?per_page={}&page={}",
                n, COMMENTS_PER_PAGE, at
            )))?
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let mut children = vec![ui::heading(format!("Comments ({})", total), 3)];
    if pages > 1 {
        let mut links = Vec::new();
        let link = |label: &str, to: u64| {
            ui::link(
                label.to_string(),
                go_to(
                    label,
                    page,
                    &[
                        ("repo", &slug.text()),
                        ("number", &n.to_string()),
                        ("comments", &to.to_string()),
                    ],
                ),
            )
        };
        if at > 1 {
            links.push(link("Older comments", at - 1));
        }
        links.push(ui::muted(format!("Page {} of {}", at, pages)));
        if at < pages {
            links.push(link("Newer comments", at + 1));
        }
        children.push(ui::row(links));
    }
    if found.is_empty() {
        children.push(ui::empty("No comments yet. Write the first one below."));
    }
    for comment in &found {
        let id = text(comment, "/id");
        let author = text(comment, "/user/login");
        let mut head = vec![
            ui::strong(author.clone()),
            ui::muted(when(&text(comment, "/created_at"), now)),
        ];
        let mine = author == me && !id.is_empty();
        let panel = format!("comment-{}", id);
        if mine {
            head.push(ui::toggle("Edit", panel.clone()));
            head.push(ui::link(
                "Delete",
                Action::new("comment.delete", "Delete this comment")
                    .param("repo", slug.text())
                    .param("id", id.clone())
                    .confirm(format!(
                        "Delete your comment on #{}? This can't be undone.",
                        n
                    )),
            ));
        }
        children.push(ui::row(head));
        children.push(ui::markdown(text(comment, "/body")));
        if mine {
            children.push(ui::panel(
                panel,
                false,
                vec![ui::form(
                    vec![comment_field(slug, "Comment", &text(comment, "/body"))],
                    Action::new("comment.edit", "Save")
                        .param("repo", slug.text())
                        .param("id", id),
                )],
            ));
        }
    }
    children.push(ui::form(
        vec![comment_field(slug, "Add a comment", "")],
        Action::new("issue.comment", "Comment")
            .param("repo", slug.text())
            .param("number", n.to_string()),
    ));
    Ok(children)
}

/// New issue. Opened from selected text, the text starts its description as a code block.
pub fn new_page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let me = cache::me(github)?;
    let selected = page_params
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("");
    let body = if selected.trim().is_empty() {
        String::new()
    } else {
        format!("{}\n\n", fence(selected, ""))
    };
    let labels: Vec<Choice> = cache::labels(github, &slug)?
        .into_iter()
        .map(|(name, _)| Choice::new(name.clone(), name))
        .collect();
    let mut people = vec![Choice::new(me.clone(), format!("{} (you)", me))];
    people.extend(
        cache::people(github, &slug)?
            .into_iter()
            .filter(|login| *login != me)
            .map(|login| Choice::new(login.clone(), login)),
    );
    let mut milestones = vec![Choice::new("", "No milestone")];
    milestones.extend(
        cache::milestones(github, &slug)?
            .into_iter()
            .map(|(n, title)| Choice::new(n.to_string(), title)),
    );
    let mut children = Vec::new();
    if let Some(picker) = context.picker("new-issue") {
        children.push(picker);
    }
    children.push(ui::muted(format!("A new issue in {}.", slug.text())));
    children.push(ui::form(
        vec![
            Field::new(FieldKind::Text, "title", "Title")
                .value(param(page_params, "title"))
                .required(),
            comment_field(&slug, "Description", &body),
            Field::new(FieldKind::Multiselect, "labels", "Labels")
                .options(labels)
                .value(json!([])),
            Field::new(FieldKind::Multiselect, "assignees", "Assignees")
                .options(people)
                .value(json!([])),
            Field::new(FieldKind::Select, "milestone", "Milestone")
                .options(milestones)
                .value(""),
        ],
        Action::new("issue.create", "Create issue")
            .icon("plus")
            .param("repo", slug.text()),
    ));
    Ok(ui::stack(children))
}

fn current(request: &ActionRequest) -> Vec<String> {
    match request.params.get("current") {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

fn picked(name: &str, chosen: bool) -> String {
    if chosen {
        format!("✓ {}", name)
    } else {
        name.to_string()
    }
}

/// Answers every issue action. `None` when it is not one.
pub fn action(github: &GitHub, request: &ActionRequest) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let slug = || -> Result<Slug> { Ok(repo::context(github.host, p)?.slug().clone()) };
    let result = match request.action.as_str() {
        "issues.search" => {
            let mut values = request.form.clone();
            values.insert("repo".into(), json!(slug()?.text()));
            let query = Query::from_params(&values);
            ActionResult::navigate(
                request.page.clone(),
                Query { page: 1, ..query }.to_params(&slug()?),
            )
        }
        "issues.save" => {
            let name = form(request, "name");
            if name.is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("Name the search first.", "warning"),
                ));
            }
            let which = List::of(&request.page);
            let mut query = p.clone();
            query.remove("repo");
            let mut searches = saved(github, which)?;
            searches.retain(|(known, _)| known != &name);
            searches.push((name.clone(), query));
            save_searches(github, which, &searches)?;
            ActionResult::refresh().with_message(format!("Saved the search '{}'.", name), "success")
        }
        "issues.apply" => {
            let which = List::of(&request.page);
            let index = param(p, "index").parse::<usize>().ok();
            let Some((_, mut query)) =
                index.and_then(|i| saved(github, which).ok()?.get(i).cloned())
            else {
                return Ok(Some(
                    ActionResult::refresh().with_message("That saved search is gone.", "warning"),
                ));
            };
            query.insert("repo".into(), json!(slug()?.text()));
            ActionResult::navigate(request.page.clone(), query)
        }
        "issues.unsave" => {
            let which = List::of(&request.page);
            let index = param(p, "index").parse::<usize>().ok();
            let mut searches = saved(github, which)?;
            match index.filter(|i| *i < searches.len()) {
                Some(i) => {
                    let (name, _) = searches.remove(i);
                    save_searches(github, which, &searches)?;
                    ActionResult::refresh()
                        .with_message(format!("Deleted the saved search '{}'.", name), "success")
                }
                None => ActionResult::refresh(),
            }
        }
        "issue.refresh" => ActionResult::refresh(),
        "issue.labels.options" => {
            let applied = current(request);
            ActionResult::options(
                cache::labels(github, &slug()?)?
                    .into_iter()
                    .map(|(name, _)| {
                        Choice::new(name.clone(), picked(&name, applied.contains(&name)))
                    })
                    .collect(),
            )
        }
        "issue.labels.set" => {
            let (slug, n) = (slug()?, issue_number(p)?);
            let label = form(request, "value");
            if label.is_empty() {
                return Ok(Some(ActionResult::default()));
            }
            if current(request).contains(&label) {
                github.delete(
                    &slug.api(&format!(
                        "issues/{}/labels/{}",
                        n,
                        crate::util::encode(&label)
                    )),
                    None,
                )?;
                ActionResult::refresh()
                    .with_message(format!("Removed {} from #{}.", label, n), "success")
            } else {
                github.post(
                    &slug.api(&format!("issues/{}/labels", n)),
                    &json!({ "labels": [label] }),
                )?;
                ActionResult::refresh()
                    .with_message(format!("Added {} to #{}.", label, n), "success")
            }
        }
        "issue.assignees.options" => {
            let assigned = current(request);
            let me = cache::me(github)?;
            let mut people = vec![me.clone()];
            people.extend(
                cache::people(github, &slug()?)?
                    .into_iter()
                    .filter(|login| *login != me),
            );
            ActionResult::options(
                people
                    .into_iter()
                    .map(|login| {
                        let label = if login == me {
                            format!("{} (you)", login)
                        } else {
                            login.clone()
                        };
                        Choice::new(login.clone(), picked(&label, assigned.contains(&login)))
                    })
                    .collect(),
            )
        }
        "issue.assignees.set" => {
            let (slug, n) = (slug()?, issue_number(p)?);
            let login = form(request, "value");
            if !valid_login(&login) {
                return Ok(Some(
                    ActionResult::default()
                        .with_message("Choose someone from the list.", "warning"),
                ));
            }
            let body = json!({ "assignees": [login] });
            if current(request).contains(&login) {
                github.delete(&slug.api(&format!("issues/{}/assignees", n)), Some(&body))?;
                ActionResult::refresh()
                    .with_message(format!("Unassigned {} from #{}.", login, n), "success")
            } else {
                github.post(&slug.api(&format!("issues/{}/assignees", n)), &body)?;
                ActionResult::refresh()
                    .with_message(format!("Assigned #{} to {}.", n, login), "success")
            }
        }
        "issue.milestone.options" => {
            let mut choices = vec![Choice::new("none", "No milestone")];
            choices.extend(
                cache::milestones(github, &slug()?)?
                    .into_iter()
                    .map(|(n, title)| Choice::new(n.to_string(), title)),
            );
            ActionResult::options(choices)
        }
        "issue.milestone.set" => {
            let (slug, n) = (slug()?, issue_number(p)?);
            let value = form(request, "value");
            let milestone = match (value.as_str(), number(&value)) {
                ("none", _) => Value::Null,
                (_, Some(m)) => json!(m),
                _ => {
                    return Ok(Some(
                        ActionResult::default()
                            .with_message("Choose a milestone from the list.", "warning"),
                    ));
                }
            };
            github.patch(
                &slug.api(&format!("issues/{}", n)),
                &json!({ "milestone": milestone }),
            )?;
            ActionResult::refresh().with_message(
                if milestone.is_null() {
                    format!("Took #{} out of its milestone.", n)
                } else {
                    format!("Set the milestone of #{}.", n)
                },
                "success",
            )
        }
        "issue.state.options" => ActionResult::options(vec![
            Choice::new("open", "Open"),
            Choice::new("completed", "Closed as completed"),
            Choice::new("not_planned", "Closed as not planned"),
        ]),
        "issue.state.set" => {
            let (slug, n) = (slug()?, issue_number(p)?);
            let (body, done) = match form(request, "value").as_str() {
                "open" => (json!({ "state": "open" }), format!("Reopened #{}.", n)),
                "completed" => (
                    json!({ "state": "closed", "state_reason": "completed" }),
                    format!("Closed #{}.", n),
                ),
                "not_planned" => (
                    json!({ "state": "closed", "state_reason": "not_planned" }),
                    format!("Closed #{} as not planned.", n),
                ),
                _ => return Ok(Some(ActionResult::default())),
            };
            github.patch(&slug.api(&format!("issues/{}", n)), &body)?;
            ActionResult::refresh().with_message(done, "success")
        }
        "issue.edit" => {
            let (slug, n) = (slug()?, issue_number(p)?);
            let title = form(request, "title");
            if title.is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("An issue needs a title.", "warning"),
                ));
            }
            github.patch(
                &slug.api(&format!("issues/{}", n)),
                &json!({ "title": title, "body": form_raw(request, "body") }),
            )?;
            ActionResult::refresh().with_message(format!("Saved #{}.", n), "success")
        }
        "issue.comment" => {
            let (slug, n) = (slug()?, issue_number(p)?);
            let body = form_raw(request, "body");
            if body.trim().is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("Write a comment first.", "warning"),
                ));
            }
            github.post(
                &slug.api(&format!("issues/{}/comments", n)),
                &json!({ "body": body }),
            )?;
            ActionResult::refresh().with_message("Comment added.", "success")
        }
        "comment.edit" => {
            let slug = slug()?;
            let id = number(&param(p, "id")).ok_or_else(|| Error::new("That is not a comment."))?;
            let body = form_raw(request, "body");
            if body.trim().is_empty() {
                return Ok(Some(ActionResult::default().with_message(
                    "A comment can't be empty. Delete it instead.",
                    "warning",
                )));
            }
            github.patch(
                &slug.api(&format!("issues/comments/{}", id)),
                &json!({ "body": body }),
            )?;
            ActionResult::refresh().with_message("Comment saved.", "success")
        }
        "comment.delete" => {
            let slug = slug()?;
            let id = number(&param(p, "id")).ok_or_else(|| Error::new("That is not a comment."))?;
            github.delete(&slug.api(&format!("issues/comments/{}", id)), None)?;
            ActionResult::refresh().with_message("Comment deleted.", "success")
        }
        "people.suggest" => {
            let query = param(p, "query").to_lowercase();
            ActionResult::options(
                cache::people(github, &slug()?)?
                    .into_iter()
                    .filter(|login| login.to_lowercase().contains(&query))
                    .take(20)
                    .map(|login| Choice::new(login.clone(), login))
                    .collect(),
            )
        }
        "issue.create" => {
            let slug = slug()?;
            let title = form(request, "title");
            if title.is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("An issue needs a title.", "warning"),
                ));
            }
            let mut body = json!({ "title": title, "body": form_raw(request, "body") });
            let labels = form_list(request, "labels");
            if !labels.is_empty() {
                body["labels"] = json!(labels);
            }
            let assignees: Vec<String> = form_list(request, "assignees")
                .into_iter()
                .filter(|login| valid_login(login))
                .collect();
            if !assignees.is_empty() {
                body["assignees"] = json!(assignees);
            }
            if let Some(milestone) = number(&form(request, "milestone")) {
                body["milestone"] = json!(milestone);
            }
            let created = github.post(&slug.api("issues"), &body)?;
            let n = text(&created, "/number");
            ActionResult::navigate("issue", params(&[("repo", &slug.text()), ("number", &n)]))
                .with_message(format!("Created #{}.", n), "success")
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::{FakeHost, act, action_named, render, shown};

    pub fn issue(n: u64, title: &str, extra: Value) -> Value {
        let mut issue = json!({
            "number": n, "title": title, "state": "open", "html_url": format!("https://github.com/acme/app/issues/{}", n),
            "user": { "login": "sam-lee" }, "labels": [], "assignees": [], "milestone": null, "comments": 0,
            "created_at": "2026-11-10T09:00:00Z", "updated_at": "2026-11-11T15:42:00Z", "body": ""
        });
        for (key, value) in extra.as_object().unwrap() {
            issue[key] = value.clone();
        }
        issue
    }

    pub fn connected() -> FakeHost {
        let host = FakeHost::connected();
        host.answer("GET", "/user", 200, json!({ "login": "octo-dev" }));
        host.answer(
            "GET",
            "/repos/acme/app/labels",
            200,
            json!([{ "name": "bug", "color": "d73a4a" }, { "name": "ui", "color": "aaaaaa" }]),
        );
        host.answer(
            "GET",
            "/repos/acme/app/milestones",
            200,
            json!([{ "number": 4, "title": "v2.4" }]),
        );
        host.answer(
            "GET",
            "/repos/acme/app/assignees",
            200,
            json!([{ "login": "octo-dev" }, { "login": "priya" }, { "login": "sam-lee" }]),
        );
        host
    }

    #[test]
    fn queries_build_list_and_search_urls() {
        let slug = Slug::parse("acme/app").unwrap();
        let query = Query::from_params(&json!({ "state": "closed", "labels": "bug,good first issue", "assignee": "priya", "milestone": "4", "page": "2" }).as_object().cloned().unwrap());
        assert_eq!(
            query.list_path(&slug),
            "repos/acme/app/issues?state=closed&labels=bug,good%20first%20issue&assignee=priya&milestone=4&sort=updated&direction=desc&per_page=30&page=2"
        );
        let mut searching = query.clone();
        searching.text = "login timeout".into();
        assert_eq!(
            searching.search_path(&slug, Some("v2.4")),
            format!(
                "search/issues?q={}&sort=updated&order=desc&per_page=30&page=2",
                crate::util::encode(
                    "repo:acme/app is:issue is:closed label:\"bug\" label:\"good first issue\" assignee:priya milestone:\"v2.4\" login timeout"
                )
            )
        );
        // What a page's address says is checked before it reaches a URL.
        let odd = Query::from_params(
            &json!({ "state": "weird", "assignee": "a b&c", "milestone": "x" })
                .as_object()
                .cloned()
                .unwrap(),
        );
        assert_eq!(
            (
                odd.state.as_str(),
                odd.assignee.as_str(),
                odd.milestone.as_str()
            ),
            ("open", "", "")
        );
        assert_eq!(Query::from_params(&query.to_params(&slug)), query);
        let none = Query {
            assignee: "none".into(),
            milestone: "none".into(),
            text: "x".into(),
            state: "all".into(),
            page: 1,
            ..Default::default()
        };
        assert!(
            crate::util::encode("no:assignee no:milestone x")
                .split("%20")
                .all(|part| none.search_path(&slug, None).contains(part))
        );
    }

    #[test]
    fn my_issues_lists_whats_assigned_to_me_without_pull_requests() {
        let host = connected();
        host.answer("GET", "/repos/acme/app/issues", 200, json!([
            issue(12, "Fix the login timeout", json!({ "labels": [{ "name": "bug" }], "assignees": [{ "login": "octo-dev" }], "comments": 2 })),
            issue(13, "A pull request", json!({ "pull_request": { "url": "x" } }))
        ]));
        let node = render(&host, "issues", json!({})).unwrap();
        let text = shown(&node);
        assert!(
            text.contains("Fix the login timeout") && !text.contains("A pull request"),
            "{}",
            text
        );
        assert!(
            host.sent_paths()
                .iter()
                .any(|p| p.starts_with("GET /repos/acme/app/issues?state=open&assignee=octo-dev&")),
            "{:?}",
            host.sent_paths()
        );
        // Each row opens its issue beside the list.
        let open = action_named(&node, "side");
        assert_eq!(
            open["params"],
            json!({ "to": "issue", "repo": "acme/app", "number": "12" })
        );
        // Labels, assignees, milestone, and state change in place.
        for id in [
            "issue.labels.set",
            "issue.assignees.set",
            "issue.milestone.set",
            "issue.state.set",
        ] {
            action_named(&node, id);
        }
        assert!(!text.contains("Next page"));
    }

    #[test]
    fn empty_lists_say_what_to_do() {
        let host = connected();
        host.answer("GET", "/repos/acme/app/issues", 200, json!([]));
        assert!(
            shown(&render(&host, "issues", json!({})).unwrap())
                .contains("No open issues in acme/app are assigned to you. Try All issues.")
        );
        assert!(
            shown(&render(&host, "all-issues", json!({ "state": "closed" })).unwrap())
                .contains("No issues match this search.")
        );
    }

    #[test]
    fn text_searches_use_the_search_api_and_page_through() {
        let host = connected();
        let items: Vec<Value> = (1..=30)
            .map(|n| issue(n, &format!("Login {}", n), json!({})))
            .collect();
        host.answer(
            "GET",
            "/search/issues",
            200,
            json!({ "total_count": 45, "items": items }),
        );
        let text = shown(&render(&host, "all-issues", json!({ "q": "login" })).unwrap());
        assert!(
            text.contains("Page 1 of 2 (45 issues)") && text.contains("Next page"),
            "{}",
            text
        );
        assert!(
            host.sent_paths().iter().any(|p| p.starts_with(
                "GET /search/issues?q=repo%3Aacme%2Fapp%20is%3Aissue%20is%3Aopen%20login"
            )),
            "{:?}",
            host.sent_paths()
        );
    }

    #[test]
    fn searches_are_saved_applied_and_deleted() {
        let host = connected();
        let saved = act(
            &host,
            "all-issues",
            "issues.save",
            json!({ "repo": "acme/app", "labels": "bug" }),
            json!({ "name": "Bugs" }),
        )
        .unwrap();
        assert_eq!(saved.message.unwrap().text, "Saved the search 'Bugs'.");
        let applied = act(
            &host,
            "all-issues",
            "issues.apply",
            json!({ "index": 0, "repo": "acme/app" }),
            json!({}),
        )
        .unwrap();
        assert_eq!(applied.navigate.unwrap().params["labels"], "bug");
        host.answer("GET", "/repos/acme/app/issues", 200, json!([]));
        let node = render(&host, "all-issues", json!({})).unwrap();
        let delete = action_named(&node, "issues.unsave");
        assert_eq!(delete["confirm"], "Delete the saved search 'Bugs'?");
        act(
            &host,
            "all-issues",
            "issues.unsave",
            json!({ "index": 0 }),
            json!({}),
        )
        .unwrap();
        assert!(
            !shown(&render(&host, "all-issues", json!({})).unwrap()).contains("\"text\":\"Bugs\"")
        );
        let searched = act(
            &host,
            "all-issues",
            "issues.search",
            json!({ "repo": "acme/app" }),
            json!({ "q": "crash", "state": "all", "labels": ["bug"] }),
        )
        .unwrap();
        let params = searched.navigate.unwrap().params;
        assert_eq!(
            (
                params["q"].as_str(),
                params["state"].as_str(),
                params["labels"].as_str()
            ),
            (Some("crash"), Some("all"), Some("bug"))
        );
    }

    #[test]
    fn labels_assignees_milestone_and_state_send_their_changes() {
        let host = connected();
        host.answer("POST", "/repos/acme/app/issues/12/labels", 200, json!([]));
        host.answer(
            "DELETE",
            "/repos/acme/app/issues/12/labels/bug",
            200,
            json!([]),
        );
        host.answer(
            "POST",
            "/repos/acme/app/issues/12/assignees",
            201,
            json!({}),
        );
        host.answer(
            "DELETE",
            "/repos/acme/app/issues/12/assignees",
            200,
            json!({}),
        );
        host.answer("PATCH", "/repos/acme/app/issues/12", 200, json!({}));
        let p = |current: Value| json!({ "repo": "acme/app", "number": "12", "current": current });
        let options = act(
            &host,
            "issues",
            "issue.labels.options",
            p(json!(["bug"])),
            json!({}),
        )
        .unwrap()
        .options
        .unwrap();
        assert_eq!(options[0].label, "✓ bug");
        assert_eq!(options[1].label, "ui");
        act(
            &host,
            "issues",
            "issue.labels.set",
            p(json!(["bug"])),
            json!({ "value": "ui" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/issues/12/labels")
                .unwrap(),
            json!({ "labels": ["ui"] })
        );
        let removed = act(
            &host,
            "issues",
            "issue.labels.set",
            p(json!(["bug"])),
            json!({ "value": "bug" }),
        )
        .unwrap();
        assert_eq!(removed.message.unwrap().text, "Removed bug from #12.");
        act(
            &host,
            "issues",
            "issue.assignees.set",
            p(json!([])),
            json!({ "value": "priya" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/issues/12/assignees")
                .unwrap(),
            json!({ "assignees": ["priya"] })
        );
        act(
            &host,
            "issues",
            "issue.assignees.set",
            p(json!(["priya"])),
            json!({ "value": "priya" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("DELETE", "/repos/acme/app/issues/12/assignees")
                .unwrap(),
            json!({ "assignees": ["priya"] })
        );
        act(
            &host,
            "issues",
            "issue.milestone.set",
            p(json!([])),
            json!({ "value": "4" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("PATCH", "/repos/acme/app/issues/12")
                .unwrap(),
            json!({ "milestone": 4 })
        );
        act(
            &host,
            "issues",
            "issue.milestone.set",
            p(json!([])),
            json!({ "value": "none" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("PATCH", "/repos/acme/app/issues/12")
                .unwrap(),
            json!({ "milestone": null })
        );
        act(
            &host,
            "issues",
            "issue.state.set",
            p(json!([])),
            json!({ "value": "not_planned" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("PATCH", "/repos/acme/app/issues/12")
                .unwrap(),
            json!({ "state": "closed", "state_reason": "not_planned" })
        );
        let people = act(
            &host,
            "issues",
            "issue.assignees.options",
            p(json!(["sam-lee"])),
            json!({}),
        )
        .unwrap()
        .options
        .unwrap();
        assert_eq!(people[0].label, "octo-dev (you)");
        assert!(people.iter().any(|choice| choice.label == "✓ sam-lee"));
        // A number from elsewhere is refused before it reaches a URL.
        assert!(
            act(
                &host,
                "issues",
                "issue.state.set",
                json!({ "repo": "acme/app", "number": "12/../13" }),
                json!({ "value": "open" })
            )
            .is_err()
        );
    }

    #[test]
    fn an_issue_shows_its_comments_branch_and_fixes_line() {
        let host = connected();
        host.answer("GET", "/repos/acme/app/issues/12", 200, issue(12, "Fix the login timeout", json!({
            "body": "Logins time out on **slow** networks.", "comments": 2, "labels": [{ "name": "bug" }]
        })));
        host.answer("GET", "/repos/acme/app/issues/12/comments", 200, json!([
            { "id": 901, "user": { "login": "priya" }, "body": "Seen it too.", "created_at": "2026-11-11T10:00:00Z" },
            { "id": 902, "user": { "login": "octo-dev" }, "body": "On it.", "created_at": "2026-11-11T16:00:00Z" }
        ]));
        let node = render(
            &host,
            "issue",
            json!({ "repo": "acme/app", "number": "12" }),
        )
        .unwrap();
        let text = shown(&node);
        for expected in [
            "#12 Fix the login timeout",
            "Logins time out on **slow** networks.",
            "Seen it too.",
            "Comments (2)",
            "42 minutes ago",
        ] {
            assert!(text.contains(expected), "{} in {}", expected, text);
        }
        let fixes = crate::tests::actions(&serde_json::to_value(&node).unwrap())
            .into_iter()
            .find(|a| a["host"]["type"] == "git.commitMessage")
            .unwrap();
        assert_eq!(fixes["host"]["text"], "Fixes #12");
        let branch = crate::tests::actions(&serde_json::to_value(&node).unwrap())
            .into_iter()
            .find(|a| a["host"]["type"] == "git.createBranch")
            .unwrap();
        assert_eq!(branch["host"]["name"], "12-fix-the-login-timeout");
        assert!(branch["confirm"].as_str().is_some());
        // Only your own comment can be edited or deleted, and deleting asks first.
        let delete = action_named(&node, "comment.delete");
        assert_eq!(delete["params"]["id"], "902");
        assert_eq!(
            delete["confirm"],
            "Delete your comment on #12? This can't be undone."
        );
        assert_eq!(text.matches("comment.edit").count(), 1);
        // The comment box suggests people to mention.
        assert_eq!(
            action_named(&node, "people.suggest")["params"]["repo"],
            "acme/app"
        );
    }

    #[test]
    fn an_issue_of_another_repository_names_it_in_the_fixes_line() {
        let host = connected();
        host.remotes
            .borrow_mut()
            .as_mut()
            .unwrap()
            .push(taskproxy_plugin_sdk::GitRepo {
                repo: "docs".into(),
                selected: false,
                branch: Some("main".into()),
                remotes: vec![taskproxy_plugin_sdk::GitRemote {
                    name: "origin".into(),
                    url: "git@github.com:acme/docs.git".into(),
                }],
            });
        let context = repo::context(&host, &params(&[("repo", "acme/docs")])).unwrap();
        assert_eq!(fixes_line(&context, 3), "Fixes acme/docs#3");
        let context = repo::context(&host, &params(&[("repo", "acme/app")])).unwrap();
        assert_eq!(fixes_line(&context, 3), "Fixes #3");
    }

    #[test]
    fn comments_are_added_edited_deleted_and_suggest_people() {
        let host = connected();
        host.answer(
            "POST",
            "/repos/acme/app/issues/12/comments",
            201,
            json!({ "id": 1 }),
        );
        host.answer(
            "PATCH",
            "/repos/acme/app/issues/comments/902",
            200,
            json!({}),
        );
        host.answer(
            "DELETE",
            "/repos/acme/app/issues/comments/902",
            204,
            Value::Null,
        );
        let added = act(
            &host,
            "issue",
            "issue.comment",
            json!({ "repo": "acme/app", "number": "12" }),
            json!({ "body": "Thanks @priya" }),
        )
        .unwrap();
        assert!(added.refresh);
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/issues/12/comments")
                .unwrap(),
            json!({ "body": "Thanks @priya" })
        );
        let empty = act(
            &host,
            "issue",
            "issue.comment",
            json!({ "repo": "acme/app", "number": "12" }),
            json!({ "body": " " }),
        )
        .unwrap();
        assert_eq!(empty.message.unwrap().theme, "warning");
        act(
            &host,
            "issue",
            "comment.edit",
            json!({ "repo": "acme/app", "id": "902" }),
            json!({ "body": "Done." }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("PATCH", "/repos/acme/app/issues/comments/902")
                .unwrap(),
            json!({ "body": "Done." })
        );
        let deleted = act(
            &host,
            "issue",
            "comment.delete",
            json!({ "repo": "acme/app", "id": "902" }),
            json!({}),
        )
        .unwrap();
        assert_eq!(deleted.message.unwrap().text, "Comment deleted.");
        let people = act(
            &host,
            "issue",
            "people.suggest",
            json!({ "repo": "acme/app", "query": "pr" }),
            json!({}),
        )
        .unwrap()
        .options
        .unwrap();
        assert_eq!(people, vec![Choice::new("priya", "priya")]);
    }

    #[test]
    fn new_issues_start_from_selected_text_and_are_created() {
        let host = connected();
        let node = render(
            &host,
            "new-issue",
            json!({ "text": "error: linking failed\n  at build" }),
        )
        .unwrap();
        let value = serde_json::to_value(&node).unwrap();
        let body = shown(&value);
        assert!(
            body.contains("```\\nerror: linking failed\\n  at build\\n```"),
            "{}",
            body
        );
        assert!(body.contains("A new issue in acme/app."));
        let empty = shown(&render(&host, "new-issue", json!({})).unwrap());
        assert!(!empty.contains("```"));
        host.answer(
            "POST",
            "/repos/acme/app/issues",
            201,
            json!({ "number": 14 }),
        );
        let created = act(&host, "new-issue", "issue.create", json!({ "repo": "acme/app" }), json!({
            "title": "Build fails to link", "body": "It fails.", "labels": ["bug"], "assignees": ["octo-dev"], "milestone": "4"
        })).unwrap();
        assert_eq!(created.navigate.as_ref().unwrap().params["number"], "14");
        assert_eq!(created.message.unwrap().text, "Created #14.");
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/issues").unwrap(),
            json!({
                "title": "Build fails to link", "body": "It fails.", "labels": ["bug"], "assignees": ["octo-dev"], "milestone": 4
            })
        );
        let untitled = act(
            &host,
            "new-issue",
            "issue.create",
            json!({ "repo": "acme/app" }),
            json!({ "title": "" }),
        )
        .unwrap();
        assert_eq!(untitled.message.unwrap().theme, "warning");
    }

    #[test]
    fn a_pull_request_number_on_the_issue_page_leads_to_its_own_page() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/issues/5",
            200,
            issue(5, "A change", json!({ "pull_request": {} })),
        );
        let node = render(&host, "issue", json!({ "number": "5" })).unwrap();
        assert!(shown(&node).contains("#5 is a pull request."));
        assert!(render(&host, "issue", json!({ "number": "abc" })).is_err());
    }
}
