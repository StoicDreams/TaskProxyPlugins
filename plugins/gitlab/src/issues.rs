//! Issues: the list with filters for whose, state, labels and milestone; one issue beside it with its description,
//! comments and images, its title, description, labels and state changed in place, and comments added; and a new
//! issue, linked to the branch checked out.
use crate::client::{GitLab, Project, encode};
use crate::images;
use crate::util::{
    day, form, form_list, form_raw, go_to, list, open, open_button, param, side, text,
};
use crate::{MOST, as_text};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Column, Field, FieldKind, Node, TableRow};
use taskproxy_plugin_sdk::*;

/// What the issues list shows, from the page's params.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// Words in the title or description, or `#12`.
    pub search: String,
    /// `mine` (assigned to you) or `all`.
    pub whose: String,
    /// `opened`, `closed` or `all`.
    pub state: String,
    pub labels: Vec<String>,
    /// A milestone's title, `None` for issues without one, or `""` for any.
    pub milestone: String,
}

impl Query {
    pub fn from_params(params: &Map<String, Value>) -> Self {
        let pick = |name: &str, allowed: &[&str]| {
            let value = param(params, name);
            if allowed.contains(&value.as_str()) {
                value
            } else {
                allowed[0].to_string()
            }
        };
        Query {
            search: param(params, "q"),
            whose: pick("whose", &["mine", "all"]),
            state: pick("state", &["opened", "closed", "all"]),
            labels: form_list(params, "labels"),
            milestone: param(params, "milestone"),
        }
    }

    pub fn to_params(&self) -> Map<String, Value> {
        let mut params = Map::new();
        for (name, value) in [
            ("q", &self.search),
            ("whose", &self.whose),
            ("state", &self.state),
            ("milestone", &self.milestone),
        ] {
            if !value.is_empty() {
                params.insert(name.to_string(), json!(value));
            }
        }
        if !self.labels.is_empty() {
            params.insert(String::from("labels"), json!(self.labels.join(",")));
        }
        params
    }

    /// The API address of the issues it finds, newest change first.
    pub fn url(&self, project: &Project) -> String {
        let scope = if self.whose == "all" {
            "all"
        } else {
            "assigned_to_me"
        };
        let mut url = project.api(&format!(
            "issues?scope={scope}&order_by=updated_at&per_page={MOST}"
        ));
        if self.state != "all" {
            url.push_str(&format!("&state={}", self.state));
        }
        if !self.labels.is_empty() {
            url.push_str(&format!("&labels={}", encode(&self.labels.join(","))));
        }
        if !self.milestone.is_empty() {
            url.push_str(&format!("&milestone={}", encode(&self.milestone)));
        }
        let search = self.search.trim().trim_start_matches('#');
        if let Ok(iid) = search.parse::<u64>() {
            url.push_str(&format!("&iids[]={iid}"));
        } else if !search.is_empty() {
            url.push_str(&format!("&search={}", encode(search)));
        }
        url
    }
}

/// The project's label names.
fn labels(gl: &GitLab, project: &Project) -> Vec<String> {
    gl.get(project.api("labels?per_page=100"))
        .map(|found| {
            list(&found, "")
                .iter()
                .map(|l| text(l, "/name"))
                .filter(|n| !n.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// The project's active milestones' titles.
fn milestones(gl: &GitLab, project: &Project) -> Vec<String> {
    gl.get(project.api("milestones?state=active&per_page=100"))
        .map(|found| {
            list(&found, "")
                .iter()
                .map(|m| text(m, "/title"))
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn names(value: &Value, pointer: &str) -> Vec<String> {
    list(value, pointer)
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

fn state_badge(issue: &Value) -> Node {
    if text(issue, "/state") == "closed" {
        ui::badge("Closed", "secondary")
    } else {
        ui::badge("Open", "success")
    }
}

fn filters(gl: &GitLab, project: &Project, query: &Query) -> Node {
    let mut milestone_choices = vec![Choice::new("", "Any"), Choice::new("None", "No milestone")];
    milestone_choices.extend(
        milestones(gl, project)
            .into_iter()
            .map(|t| Choice::new(t.clone(), t)),
    );
    Node::Form {
        fields: vec![
            Field::new(FieldKind::Text, "q", "Search")
                .value(query.search.clone())
                .placeholder("Words, or #12"),
            Field::new(FieldKind::Select, "whose", "Assigned to")
                .options(vec![
                    Choice::new("mine", "You"),
                    Choice::new("all", "Anyone"),
                ])
                .value(query.whose.clone()),
            Field::new(FieldKind::Select, "state", "State")
                .options(vec![
                    Choice::new("opened", "Open"),
                    Choice::new("closed", "Closed"),
                    Choice::new("all", "Open and closed"),
                ])
                .value(query.state.clone()),
            Field::new(FieldKind::Multiselect, "labels", "Labels")
                .options(
                    labels(gl, project)
                        .into_iter()
                        .map(|l| Choice::new(l.clone(), l))
                        .collect(),
                )
                .value(json!(query.labels)),
            Field::new(FieldKind::Select, "milestone", "Milestone")
                .options(milestone_choices)
                .value(query.milestone.clone()),
        ],
        submit: Action::new("issues.search", "Refresh").icon("refresh"),
        cancel: None,
        buttons: vec![ui::button(
            go_to("New issue", "new-issue", &[]).icon("plus"),
            "primary",
        )],
        children: Vec::new(),
        inline: true,
        changed: Some(Action::new("issues.search", "Search").icon("magnifying-glass")),
    }
}

/// The issues list, each opened beside it.
pub fn list_page(gl: &GitLab, project: &Project, params: &Map<String, Value>) -> Result<Node> {
    let query = Query::from_params(params);
    let found = gl.get(query.url(project))?;
    let mut children = vec![
        ui::muted(format!("Issues in {}", project.path)),
        filters(gl, project, &query),
    ];
    let rows: Vec<TableRow> = list(&found, "")
        .iter()
        .take(MOST)
        .map(|issue| {
            let iid = text(issue, "/iid");
            TableRow {
                cells: vec![
                    ui::text(format!("#{iid}")),
                    Node::Clip {
                        text: text(issue, "/title"),
                        max: 70,
                        tip: 200,
                        action: None,
                        always: false,
                        muted: false,
                        theme: String::new(),
                    },
                    ui::muted(names(issue, "/labels").join(", ")),
                    ui::muted(text(issue, "/milestone/title")),
                    state_badge(issue),
                    ui::muted(day(&text(issue, "/updated_at"))),
                ],
                action: Some(side(format!("Open #{iid}"), "issue", &[("iid", &iid)])),
                theme: String::new(),
            }
        })
        .collect();
    if rows.is_empty() {
        children.push(ui::empty(if query == Query::from_params(&Map::new()) {
            "No open issues are assigned to you in this project."
        } else {
            "No issues match these filters."
        }));
    } else {
        children.push(Node::Table {
            columns: ["Issue", "Title", "Labels", "Milestone", "State", "Updated"]
                .into_iter()
                .map(Column::from)
                .collect(),
            rows,
            angled: false,
        });
    }
    Ok(ui::stack(children))
}

pub fn iid_param(params: &Map<String, Value>) -> Result<u64> {
    param(params, "iid")
        .trim_start_matches('#')
        .parse()
        .map_err(|_| Error::new("Which issue?"))
}

/// Comments, each with its images; GitLab's own notes of what changed, quietly.
pub fn notes(gl: &GitLab, project: &Project, found: &Value) -> Vec<Node> {
    let mut children = Vec::new();
    for note in list(found, "") {
        let who = text(note, "/author/name");
        if note["system"] == true {
            children.push(ui::muted(format!(
                "{who} {} ({})",
                text(note, "/body"),
                day(&text(note, "/created_at"))
            )));
            continue;
        }
        children.push(ui::row(vec![
            ui::strong(who),
            ui::muted(day(&text(note, "/created_at"))),
        ]));
        children.push(images::markdown(gl, project, &text(note, "/body")));
    }
    if children.is_empty() {
        children.push(ui::empty("No comments yet. Write the first one below."));
    }
    children
}

/// One issue.
pub fn page(gl: &GitLab, project: &Project, params: &Map<String, Value>) -> Result<Node> {
    let iid = iid_param(params)?;
    let issue = gl.get(project.api(&format!("issues/{iid}")))?;
    let found = gl.get(project.api(&format!(
        "issues/{iid}/notes?sort=asc&order_by=created_at&per_page=100"
    )))?;
    let title = text(&issue, "/title");
    let applied = names(&issue, "/labels");
    let mut toolbar: Vec<Node> = open_button(&text(&issue, "/web_url")).into_iter().collect();
    toolbar.push(ui::button(
        Action::new("issue.refresh", "Refresh").icon("refresh"),
        "",
    ));
    toolbar.push(ui::toggle("Edit", "issue-edit"));
    let pick = |id: &str, label: &str| {
        Action::new(id, label)
            .param("iid", iid)
            .param("current", json!(applied))
    };
    let closed = text(&issue, "/state") == "closed";
    let assignees: Vec<String> = list(&issue, "/assignees")
        .iter()
        .map(|a| text(a, "/name"))
        .collect();
    let milestone = text(&issue, "/milestone/title");
    let description = text(&issue, "/description");
    let mut children = vec![
        ui::heading(format!("#{iid} {title}"), 2),
        ui::toolbar(toolbar),
        ui::panel(
            "issue-edit",
            false,
            vec![ui::form(
                vec![
                    Field::new(FieldKind::Text, "title", "Title")
                        .value(title.clone())
                        .required(),
                    Field::new(FieldKind::Textarea, "description", "Description")
                        .value(description.clone()),
                ],
                Action::new("issue.edit", "Save")
                    .icon("save")
                    .param("iid", iid),
            )],
        ),
        Node::Properties {
            items: vec![
                ui::property(
                    "State",
                    Node::Select {
                        text: if closed {
                            "Closed".into()
                        } else {
                            "Open".into()
                        },
                        theme: if closed {
                            "secondary".into()
                        } else {
                            "success".into()
                        },
                        options: pick("issue.state.options", "State"),
                        action: pick("issue.state.set", "Open or close the issue"),
                    },
                ),
                ui::property(
                    "Labels",
                    Node::Select {
                        text: if applied.is_empty() {
                            String::from("No labels")
                        } else {
                            applied.join(", ")
                        },
                        theme: String::new(),
                        options: pick("issue.labels.options", "Labels"),
                        action: pick("issue.labels.set", "Add or remove a label"),
                    },
                ),
                ui::property(
                    "Milestone",
                    ui::text(if milestone.is_empty() {
                        String::from("No milestone")
                    } else {
                        milestone
                    }),
                ),
                ui::property(
                    "Assignees",
                    ui::text(if assignees.is_empty() {
                        String::from("Nobody")
                    } else {
                        assignees.join(", ")
                    }),
                ),
                ui::property(
                    "Opened",
                    ui::text(format!(
                        "{} by {}",
                        day(&text(&issue, "/created_at")),
                        text(&issue, "/author/name")
                    )),
                ),
                ui::property(
                    "On GitLab",
                    open(&text(&issue, "/web_url"), &format!("#{iid}")),
                ),
            ],
        },
        if description.trim().is_empty() {
            ui::muted("No description.")
        } else {
            images::markdown(gl, project, &description)
        },
        ui::heading("Comments", 3),
    ];
    children.extend(notes(gl, project, &found));
    children.push(ui::form(
        vec![Field::new(FieldKind::Textarea, "body", "Add a comment").placeholder("Markdown")],
        Action::new("issue.comment", "Comment")
            .icon("send")
            .param("iid", iid),
    ));
    Ok(ui::stack(children))
}

/// The line a new issue's description ends with, naming the branch it's for.
pub fn branch_line(branch: &str) -> String {
    format!("Branch: `{}`", branch.replace('`', ""))
}

/// A new issue, for the branch checked out.
pub fn new_page(gl: &GitLab, project: &Project, params: &Map<String, Value>) -> Result<Node> {
    let branch = gl.host.current_branch().ok().flatten().unwrap_or_default();
    let mut children = vec![ui::muted(format!("A new issue in {}.", project.path))];
    if !branch.is_empty() {
        children.push(ui::muted(format!(
            "It's linked to the branch {branch}: the description names it."
        )));
    }
    children.push(ui::form(
        vec![
            Field::new(FieldKind::Text, "title", "Title")
                .value(param(params, "title"))
                .required(),
            Field::new(FieldKind::Textarea, "description", "Description").placeholder("Markdown"),
            Field::new(FieldKind::Multiselect, "labels", "Labels")
                .options(
                    labels(gl, project)
                        .into_iter()
                        .map(|l| Choice::new(l.clone(), l))
                        .collect(),
                )
                .value(json!([])),
        ],
        Action::new("issue.create", "Create issue")
            .icon("plus")
            .param("branch", branch),
    ));
    Ok(ui::stack(children))
}

fn current(request: &ActionRequest) -> Vec<String> {
    names(&Value::Object(request.params.clone()), "/current")
}

fn done(text: String) -> ActionResult {
    ActionResult::refresh().with_message(text, "success")
}

/// Answers the issue actions; `None` for another.
pub fn action(
    gl: &GitLab,
    project: &Project,
    request: &ActionRequest,
) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let issue = |iid: u64| project.api(&format!("issues/{iid}"));
    Ok(Some(match request.action.as_str() {
        "issues.search" => ActionResult::navigate(
            request.page.clone(),
            Query::from_params(&request.form).to_params(),
        ),
        "issue.refresh" => ActionResult::refresh(),
        "issue.edit" => {
            let iid = iid_param(p)?;
            let title = form(request, "title");
            if title.is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("Give the issue a title.", "warning"),
                ));
            }
            gl.put(
                issue(iid),
                &json!({ "title": title, "description": form_raw(request, "description") }),
            )?;
            done(format!("Saved #{iid}."))
        }
        "issue.labels.options" => {
            let applied = current(request);
            ActionResult::options(
                labels(gl, project)
                    .into_iter()
                    .map(|name| {
                        Choice::new(
                            name.clone(),
                            if applied.contains(&name) {
                                format!("✓ {name}")
                            } else {
                                name
                            },
                        )
                    })
                    .collect(),
            )
        }
        "issue.labels.set" => {
            let iid = iid_param(p)?;
            let label = form(request, "value");
            if label.is_empty() {
                return Ok(Some(ActionResult::default()));
            }
            let removing = current(request).contains(&label);
            let mut change = Map::new();
            change.insert(
                String::from(if removing {
                    "remove_labels"
                } else {
                    "add_labels"
                }),
                json!(label),
            );
            gl.put(issue(iid), &Value::Object(change))?;
            done(if removing {
                format!("Removed {label} from #{iid}.")
            } else {
                format!("Added {label} to #{iid}.")
            })
        }
        "issue.state.options" => ActionResult::options(vec![
            Choice::new("reopen", "Open"),
            Choice::new("close", "Closed"),
        ]),
        "issue.state.set" => {
            let iid = iid_param(p)?;
            let event = form(request, "value");
            if event != "close" && event != "reopen" {
                return Ok(Some(ActionResult::default()));
            }
            gl.put(issue(iid), &json!({ "state_event": event }))?;
            done(if event == "close" {
                format!("Closed #{iid}.")
            } else {
                format!("Opened #{iid} again.")
            })
        }
        "issue.comment" => {
            let iid = iid_param(p)?;
            let body = form_raw(request, "body");
            if body.trim().is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("Write the comment first.", "warning"),
                ));
            }
            // (Typed by the user, so a quick action in it is theirs to run)
            gl.post(
                project.api(&format!("issues/{iid}/notes")),
                &json!({ "body": body }),
            )?;
            done(format!("Commented on #{iid}."))
        }
        "issue.create" => {
            let title = form(request, "title");
            if title.is_empty() {
                return Ok(Some(
                    ActionResult::default().with_message("Give the issue a title.", "warning"),
                ));
            }
            let mut description = form_raw(request, "description").trim_end().to_string();
            let branch = param(p, "branch");
            if !branch.is_empty() {
                if !description.is_empty() {
                    description.push_str("\n\n");
                }
                description.push_str(&as_text(&branch_line(&branch)));
            }
            let made = gl.post(project.api("issues"), &json!({ "title": title, "description": description, "labels": form_list(&request.form, "labels").join(",") }))?;
            let iid = text(&made, "/iid");
            let mut to = Map::new();
            to.insert(String::from("iid"), json!(iid));
            ActionResult::navigate("issue", to).with_message(format!("Created #{iid}."), "success")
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
            page: String::from("issue"),
            action: action.to_string(),
            params: params.as_object().unwrap().clone(),
            form: form.as_object().unwrap().clone(),
            ..Default::default()
        }
    }

    fn render(host: &FakeHost, page: &str, params: Value) -> String {
        serde_json::to_string(
            &GitLabPlugin
                .render(
                    host,
                    RenderRequest {
                        page: page.to_string(),
                        params: params.as_object().unwrap().clone(),
                    },
                )
                .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn issue_filters_ask_gitlab_for_labels_milestone_and_state() {
        let project = Project {
            path: String::from("acme/shop"),
        };
        let plain = Query::from_params(&Map::new());
        assert_eq!(
            (plain.whose.as_str(), plain.state.as_str()),
            ("mine", "opened")
        );
        let url = plain.url(&project);
        assert!(
            url.contains("scope=assigned_to_me")
                && url.contains("&state=opened")
                && !url.contains("labels="),
            "{url}"
        );
        let query = Query::from_params(json!({ "whose": "all", "state": "all", "labels": "bug,ui kit", "milestone": "Spring 2", "q": "login" }).as_object().unwrap());
        let url = query.url(&project);
        assert!(
            url.contains("scope=all") && !url.contains("state="),
            "all states: no state asked: {url}"
        );
        assert!(
            url.contains("&labels=bug%2Cui%20kit")
                && url.contains("&milestone=Spring%202")
                && url.ends_with("&search=login"),
            "{url}"
        );
        assert_eq!(
            Query::from_params(&query.to_params()),
            query,
            "the filters survive the page's params"
        );
        assert_eq!(
            Query::from_params(json!({ "state": "nonsense" }).as_object().unwrap()).state,
            "opened"
        );
    }

    /// The list shows its filters and each issue, which opens beside it; a search goes to the same page.
    #[test]
    fn the_issue_list_filters_and_opens_issues_beside_it() {
        let host = FakeHost::connected();
        host.answer("GET", "issues", 200, json!([{ "iid": 12, "title": "Fix the login", "labels": ["bug"], "milestone": { "title": "Spring" }, "state": "opened", "updated_at": "2026-11-30T10:00:00Z" }]));
        host.answer(
            "GET",
            "labels",
            200,
            json!([{ "name": "bug" }, { "name": "ui" }]),
        );
        host.answer("GET", "milestones", 200, json!([{ "title": "Spring" }]));
        let page = render(&host, "issues", json!({ "labels": "bug" }));
        assert!(
            page.contains("Fix the login")
                && page.contains("Spring")
                && page.contains("\"labels\""),
            "{page}"
        );
        assert!(
            page.contains("\"id\":\"side\"")
                && page.contains("\"to\":\"issue\"")
                && page.contains("\"iid\":\"12\""),
            "opens beside: {page}"
        );
        assert!(host.sent.borrow()[0].url.contains("&labels=bug"));
        let searched = GitLabPlugin
            .action(
                &host,
                ActionRequest {
                    page: String::from("issues"),
                    action: String::from("issues.search"),
                    form: json!({ "state": "closed", "labels": ["ui"] })
                        .as_object()
                        .unwrap()
                        .clone(),
                    ..Default::default()
                },
            )
            .unwrap();
        let to = searched.navigate.unwrap();
        assert_eq!(
            (to.page.as_str(), &to.params["state"], &to.params["labels"]),
            ("issues", &json!("closed"), &json!("ui"))
        );
    }

    /// One issue shows its description and comments with their images, its labels and state change in place, its
    /// title and description are saved, and comments are added.
    #[test]
    fn an_issue_shows_its_comments_and_is_edited_in_place() {
        let host = FakeHost::connected();
        host.answer("GET", "issues/12", 200, json!({ "iid": 12, "title": "Fix the login", "description": "It breaks:\n\n![shot](/uploads/abc/shot.png)", "labels": ["bug"], "state": "opened", "author": { "name": "Sam" }, "web_url": "https://gitlab.com/acme/shop/-/issues/12" }));
        host.answer("GET", "issues/12/notes", 200, json!([
            { "body": "Same here ![b](/uploads/def/b.jpg)", "author": { "name": "Ana" }, "system": false, "created_at": "2026-12-01T00:00:00Z" },
            { "body": "added ~bug label", "author": { "name": "Sam" }, "system": true },
        ]));
        host.answer("GET", "uploads/abc/shot.png", 200, json!("UE5H"));
        host.answer("GET", "uploads/def/b.jpg", 200, json!("SlBH"));
        let page = render(&host, "issue", json!({ "iid": "12" }));
        assert!(
            page.contains("data:image/png;base64,UE5H")
                && page.contains("data:image/jpeg;base64,SlBH"),
            "{page}"
        );
        assert!(
            page.contains("Same here") && page.contains("Sam added ~bug label"),
            "{page}"
        );
        assert!(
            page.contains("issue.labels.set")
                && page.contains("issue.state.set")
                && page.contains("issue.edit")
                && page.contains("issue.comment"),
            "{page}"
        );

        host.answer("PUT", "issues/12", 200, json!({}));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.labels.set",
                    json!({ "iid": 12, "current": ["bug"] }),
                    json!({ "value": "bug" }),
                ),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "remove_labels": "bug" }));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.labels.set",
                    json!({ "iid": 12, "current": ["bug"] }),
                    json!({ "value": "ui" }),
                ),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "add_labels": "ui" }));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.state.set",
                    json!({ "iid": 12 }),
                    json!({ "value": "close" }),
                ),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "state_event": "close" }));
        GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.edit",
                    json!({ "iid": 12 }),
                    json!({ "title": " Fix login ", "description": "New words\n" }),
                ),
            )
            .unwrap();
        assert_eq!(
            host.sent_body(),
            json!({ "title": "Fix login", "description": "New words\n" })
        );
        host.answer(
            "GET",
            "labels",
            200,
            json!([{ "name": "bug" }, { "name": "ui" }]),
        );
        let options = GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.labels.options",
                    json!({ "iid": 12, "current": ["bug"] }),
                    json!({}),
                ),
            )
            .unwrap()
            .options
            .unwrap();
        assert_eq!(
            (options[0].label.as_str(), options[1].label.as_str()),
            ("✓ bug", "ui")
        );

        host.answer("POST", "issues/12/notes", 201, json!({}));
        assert!(
            GitLabPlugin
                .action(
                    &host,
                    ask(
                        "issue.comment",
                        json!({ "iid": 12 }),
                        json!({ "body": "  " })
                    )
                )
                .unwrap()
                .message
                .unwrap()
                .theme
                == "warning",
            "an empty comment isn't sent"
        );
        GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.comment",
                    json!({ "iid": 12 }),
                    json!({ "body": "Fixed on my side" }),
                ),
            )
            .unwrap();
        assert_eq!(host.sent_body(), json!({ "body": "Fixed on my side" }));
    }

    /// A new issue is linked to the branch checked out, by a line in its description, and opens once made.
    #[test]
    fn a_new_issue_names_the_branch_it_is_for() {
        let host = FakeHost::connected();
        *host.branch.borrow_mut() = Some(String::from("feature/login"));
        host.answer("GET", "labels", 200, json!([{ "name": "bug" }]));
        let page = render(&host, "new-issue", json!({}));
        assert!(
            page.contains("feature/login") && page.contains("issue.create"),
            "{page}"
        );
        host.answer("POST", "issues", 201, json!({ "iid": 31 }));
        let made = GitLabPlugin
            .action(
                &host,
                ask(
                    "issue.create",
                    json!({ "branch": "feature/login" }),
                    json!({ "title": "Login breaks", "description": "Steps\n", "labels": ["bug"] }),
                ),
            )
            .unwrap();
        assert_eq!(
            host.sent_body(),
            json!({ "title": "Login breaks", "description": "Steps\n\nBranch: `feature/login`", "labels": "bug" })
        );
        let to = made.navigate.unwrap();
        assert_eq!(
            (to.page.as_str(), &to.params["iid"]),
            ("issue", &json!("31"))
        );
        assert!(
            GitLabPlugin
                .action(
                    &host,
                    ask("issue.create", json!({}), json!({ "title": "" }))
                )
                .unwrap()
                .navigate
                .is_none(),
            "no title, no issue"
        );
    }
}
