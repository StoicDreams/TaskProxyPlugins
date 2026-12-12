//! Releases: the list, one release with Publish and Delete for a draft, and New release, whose notes GitHub writes
//! from the changes since the last release and the user's AI can rewrite. A new release is always made as a draft,
//! and published only by a separate click that asks first.
use crate::cache;
use crate::client::GitHub;
use crate::repo::{self, Slug};
use crate::util::{form, form_bool, form_raw, list, number, param, params, text, valid_ref, when};
use crate::{go_to, open_on_github, side};
use taskproxy_plugin_sdk::ui::{self, Action, Column, Field, FieldKind, Node, TableRow};
use taskproxy_plugin_sdk::{
    ActionRequest, ActionResult, CreateReleaseRequest, CreatedRelease, Error, Map, Result, Value,
    json,
};

const PER_PAGE: u64 = 20;

fn badge(release: &Value) -> Node {
    if release.get("draft") == Some(&json!(true)) {
        ui::badge("Draft", "warning")
    } else if release.get("prerelease") == Some(&json!(true)) {
        ui::badge("Pre-release", "info")
    } else {
        ui::badge("Published", "success")
    }
}

fn title(release: &Value) -> String {
    Some(text(release, "/name"))
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| text(release, "/tag_name"))
}

pub fn list_page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let page = number(&param(page_params, "page")).unwrap_or(1);
    let found = github.get(&slug.api(&format!("releases?per_page={}&page={}", PER_PAGE, page)))?;
    let releases = list(&found, "");
    let now = github.host.now_ms()?;
    let mut children = Vec::new();
    if let Some(picker) = context.picker("releases") {
        children.push(picker);
    }
    children.push(ui::toolbar(vec![
        ui::button(
            go_to("New release", "new-release", &[("repo", &slug.text())]).icon("plus"),
            "primary",
        ),
        ui::button(
            Action::new("releases.refresh", "Refresh").icon("refresh"),
            "",
        ),
    ]));
    if releases.is_empty() {
        children.push(ui::empty(if page > 1 {
            "No more releases."
        } else {
            "No releases yet. Draft the first one with New release."
        }));
    } else {
        children.push(Node::Table {
            columns: ["Release", "Tag", "State", "Published", "By"]
                .into_iter()
                .map(Column::from)
                .collect(),
            rows: releases
                .iter()
                .map(|release| {
                    let id = text(release, "/id");
                    let published = text(release, "/published_at");
                    TableRow {
                        cells: vec![
                            ui::text(title(release)),
                            ui::text(text(release, "/tag_name")),
                            badge(release),
                            ui::muted(if published.is_empty() {
                                "Not published".into()
                            } else {
                                when(&published, now)
                            }),
                            ui::text(text(release, "/author/login")),
                        ],
                        action: Some(side(
                            format!("Open {}", title(release)),
                            "release",
                            &[("repo", &slug.text()), ("id", &id)],
                        )),
                        theme: String::new(),
                    }
                })
                .collect(),
            angled: false,
        });
    }
    let mut paging = Vec::new();
    if page > 1 {
        paging.push(ui::link(
            "Newer releases",
            go_to(
                "Newer releases",
                "releases",
                &[("repo", &slug.text()), ("page", &(page - 1).to_string())],
            ),
        ));
    }
    if releases.len() as u64 == PER_PAGE {
        paging.push(ui::link(
            "Older releases",
            go_to(
                "Older releases",
                "releases",
                &[("repo", &slug.text()), ("page", &(page + 1).to_string())],
            ),
        ));
    }
    if !paging.is_empty() {
        children.push(ui::row(paging));
    }
    Ok(ui::stack(children))
}

fn release_id(page_params: &Map<String, Value>) -> Result<u64> {
    let given = param(page_params, "id");
    number(&given).ok_or_else(|| Error(format!("'{}' is not a release.", given)))
}

pub fn page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let id = release_id(page_params)?;
    let release = github.get(&slug.api(&format!("releases/{}", id)))?;
    let now = github.host.now_ms()?;
    let name = title(&release);
    let draft = release.get("draft") == Some(&json!(true));
    let mut toolbar = Vec::new();
    if let Some(open) = open_on_github(&text(&release, "/html_url")) {
        toolbar.push(open);
    }
    let action = |id_text: &str, label: &str| {
        Action::new(id_text, label)
            .param("repo", slug.text())
            .param("id", id.to_string())
    };
    if draft {
        toolbar.push(ui::button(
            action("release.publish", "Publish release")
                .icon("send")
                .confirm(format!(
                    "Publish {}? Everyone who can see {} sees it, and people watching it are told.",
                    name,
                    slug.text()
                )),
            "primary",
        ));
        toolbar.push(ui::button(
            action("release.delete", "Delete draft")
                .icon("trash")
                .confirm(format!(
                    "Delete the draft release {}? This can't be undone.",
                    name
                )),
            "danger",
        ));
    }
    toolbar.push(ui::toggle("Edit", "release-edit"));
    let published = text(&release, "/published_at");
    let body = text(&release, "/body");
    Ok(ui::stack(vec![
        ui::row(vec![badge(&release), ui::heading(name.clone(), 2)]),
        ui::muted(format!(
            "{} from {}, by {}, {}.",
            text(&release, "/tag_name"),
            text(&release, "/target_commitish"),
            text(&release, "/author/login"),
            if published.is_empty() {
                format!("drafted {}", when(&text(&release, "/created_at"), now))
            } else {
                format!("published {}", when(&published, now))
            }
        )),
        ui::toolbar(toolbar),
        ui::panel(
            "release-edit",
            false,
            vec![ui::form(
                vec![
                    Field::new(FieldKind::Text, "name", "Name").value(text(&release, "/name")),
                    Field::new(FieldKind::Textarea, "body", "Notes").value(body.clone()),
                    Field::new(FieldKind::Checkbox, "prerelease", "Pre-release")
                        .value(release.get("prerelease") == Some(&json!(true))),
                ],
                action("release.edit", "Save").icon("save"),
            )],
        ),
        if body.trim().is_empty() {
            ui::muted("No notes.")
        } else {
            ui::markdown(body)
        },
    ]))
}

fn draft_key(slug: &Slug) -> String {
    format!("releaseDraft:{}", slug.text())
}

/// New release: notes from GitHub, rewritten with AI if wanted, then a draft release.
pub fn new_page(github: &GitHub, page_params: &Map<String, Value>) -> Result<Node> {
    let context = repo::context(github.host, page_params)?;
    let slug = context.slug().clone();
    let info = cache::repo_info(github, &slug)?;
    let draft = github
        .host
        .store_get(&draft_key(&slug))?
        .unwrap_or(Value::Null);
    let latest = match github.get(&slug.api("releases/latest")) {
        Ok(latest) => text(&latest, "/tag_name"),
        Err(error) if error.0.starts_with(crate::client::NOT_FOUND) => String::new(),
        Err(error) => return Err(error),
    };
    let value = |name: &str, fallback: &str| {
        Some(text(&draft, &format!("/{}", name)))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| fallback.to_string())
    };
    let tag = value("tag", "");
    let target = value("target", &info.default_branch);
    let previous = value("previous", &latest);
    let notes = text(&draft, "/body");
    let mut children = Vec::new();
    if let Some(picker) = context.picker("new-release") {
        children.push(picker);
    }
    children.push(ui::muted(if latest.is_empty() {
        format!("{} has no releases yet.", slug.text())
    } else {
        format!("The latest release of {} is {}.", slug.text(), latest)
    }));
    children.push(ui::heading("Notes from GitHub", 3));
    children.push(ui::form(
        vec![
            Field::new(FieldKind::Text, "tag", "Tag")
                .value(tag.clone())
                .placeholder("v2.4.0")
                .required()
                .help(
                    "Made from the target when the release is published, if it doesn't exist yet.",
                ),
            Field::new(FieldKind::Text, "target", "Target")
                .value(target.clone())
                .required(),
            Field::new(FieldKind::Text, "previous", "Since")
                .value(previous)
                .placeholder("The latest release")
                .help("The tag the notes start from."),
        ],
        Action::new("release.notes", "Write notes from the changes")
            .icon("list")
            .param("repo", slug.text()),
    ));
    if !notes.trim().is_empty() {
        children.push(Node::Form {
            fields: vec![Field::new(FieldKind::Text, "guide", "Rewrite with AI")
                .placeholder("Such as: short, for users, with the biggest change first")
                .help("Sends the notes below to your AI, which rewrites them here for you to change.")],
            submit: Action::new("release.ai", "Rewrite with AI").icon("sparkles").param("repo", slug.text()),
            cancel: None,
            buttons: vec![ui::button(
                Action::new("release.discard", "Clear the notes")
                    .param("repo", slug.text())
                    .confirm("Clear the notes and tag written here?"),
                "secondary",
            )],
            children: Vec::new(),
            inline: true,
            changed: None,
        });
    }
    children.push(ui::heading("Draft release", 3));
    children.push(ui::form(
        vec![
            Field::new(FieldKind::Text, "tag", "Tag").value(tag.clone()).required(),
            Field::new(FieldKind::Text, "target", "Target").value(target),
            Field::new(FieldKind::Text, "name", "Name").value(value("name", &tag)),
            Field::new(FieldKind::Textarea, "body", "Notes").value(notes),
            Field::new(FieldKind::Checkbox, "prerelease", "Pre-release").value(false),
        ],
        Action::new("release.create", "Create draft release")
            .icon("tag")
            .param("repo", slug.text())
            .confirm("Create this as a draft release on GitHub? Nobody else sees it until you publish it."),
    ));
    Ok(ui::stack(children))
}

const AI_INSTRUCTIONS: &str = "Rewrite these release notes for the people who use the software: group the changes \
under short headings such as New, Improved, and Fixed, put the biggest change first, say what each change means for \
them in plain words, and keep each pull request's link or number. Answer with the notes alone, in GitHub markdown. \
Don't invent changes that aren't in the notes.";

/// A release made from Task Proxy's Release tab (the spec's `create_release`), with its notes as written there: a
/// draft when asked, the tag made at `target` (the default branch) when the repository doesn't have it.
pub fn create(github: &GitHub, request: &CreateReleaseRequest) -> Result<CreatedRelease> {
    let tag = request.tag.trim();
    let target = request
        .target
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if !valid_ref(tag) || target.is_some_and(|t| !valid_ref(t)) {
        return Err(Error::new("Name the release's tag, such as v2.4.0."));
    }
    let slug = repo::context_of_folder(github.host, &request.repo)?
        .slug()
        .clone();
    let name = Some(request.name.trim())
        .filter(|n| !n.is_empty())
        .unwrap_or(tag);
    let mut body = json!({ "tag_name": tag, "name": name, "body": request.body, "draft": request.draft, "prerelease": request.prerelease });
    if let Some(target) = target {
        body["target_commitish"] = json!(target);
    }
    let created = github.post(&slug.api("releases"), &body)?;
    Ok(CreatedRelease {
        name: text(&created, "/name"),
        tag: text(&created, "/tag_name"),
        url: text(&created, "/html_url"),
        draft: created.get("draft") == Some(&json!(true)),
    })
}

pub fn action(github: &GitHub, request: &ActionRequest) -> Result<Option<ActionResult>> {
    let p = &request.params;
    let slug = || -> Result<Slug> { Ok(repo::context(github.host, p)?.slug().clone()) };
    let result = match request.action.as_str() {
        "releases.refresh" => ActionResult::refresh(),
        "release.notes" => {
            let slug = slug()?;
            let (tag, target, previous) = (
                form(request, "tag"),
                form(request, "target"),
                form(request, "previous"),
            );
            if !valid_ref(&tag)
                || !valid_ref(&target)
                || (!previous.is_empty() && !valid_ref(&previous))
            {
                return Ok(Some(ActionResult::default().with_message(
                    "Name the tag and the branch it is made from.",
                    "warning",
                )));
            }
            let mut body = json!({ "tag_name": tag, "target_commitish": target });
            if !previous.is_empty() {
                body["previous_tag_name"] = json!(previous);
            }
            let notes = github.post(&slug.api("releases/generate-notes"), &body)?;
            github.host.store_set(
                &draft_key(&slug),
                Some(json!({ "tag": tag, "target": target, "previous": previous, "name": text(&notes, "/name"), "body": text(&notes, "/body") })),
            )?;
            ActionResult::refresh().with_message(
                "Notes written below. Change them as you like, then create the draft.",
                "success",
            )
        }
        "release.ai" => {
            let slug = slug()?;
            let mut draft = github
                .host
                .store_get(&draft_key(&slug))?
                .unwrap_or(json!({}));
            let notes = text(&draft, "/body");
            if notes.trim().is_empty() {
                return Ok(Some(
                    ActionResult::default()
                        .with_message("Write notes from the changes first.", "warning"),
                ));
            }
            let guide = form(request, "guide");
            let text_sent = if guide.is_empty() {
                notes
            } else {
                format!("The author asks: {}\n\n{}", guide, notes)
            };
            let written = github.host.ai_write(AI_INSTRUCTIONS, &text_sent)?;
            if written.trim().is_empty() {
                return Ok(Some(ActionResult::default().with_message(
                    "The AI wrote nothing. Try again, or edit the notes yourself.",
                    "warning",
                )));
            }
            draft["body"] = json!(written.trim());
            github.host.store_set(&draft_key(&slug), Some(draft))?;
            ActionResult::refresh().with_message(
                "The AI's notes are below. Read them and fix what it got wrong.",
                "success",
            )
        }
        "release.discard" => {
            github.host.store_set(&draft_key(&slug()?), None)?;
            ActionResult::refresh().with_message("Cleared.", "success")
        }
        "release.create" => {
            let slug = slug()?;
            let tag = form(request, "tag");
            let target = form(request, "target");
            if !valid_ref(&tag) || (!target.is_empty() && !valid_ref(&target)) {
                return Ok(Some(ActionResult::default().with_message(
                    "Name the release's tag, such as v2.4.0.",
                    "warning",
                )));
            }
            let mut body = json!({
                "tag_name": tag, "name": Some(form(request, "name")).filter(|n| !n.is_empty()).unwrap_or_else(|| tag.clone()),
                "body": form_raw(request, "body"), "draft": true, "prerelease": form_bool(request, "prerelease")
            });
            if !target.is_empty() {
                body["target_commitish"] = json!(target);
            }
            let created = github.post(&slug.api("releases"), &body)?;
            github.host.store_set(&draft_key(&slug), None)?;
            ActionResult::navigate(
                "release",
                params(&[("repo", &slug.text()), ("id", &text(&created, "/id"))]),
            )
            .with_message(
                format!("Drafted {}. Publish it when it's ready.", tag),
                "success",
            )
        }
        "release.publish" => {
            let (slug, id) = (slug()?, release_id(p)?);
            let published = github.patch(
                &slug.api(&format!("releases/{}", id)),
                &json!({ "draft": false }),
            )?;
            ActionResult::refresh()
                .with_message(format!("Published {}.", title(&published)), "success")
        }
        "release.edit" => {
            let (slug, id) = (slug()?, release_id(p)?);
            github.patch(
                &slug.api(&format!("releases/{}", id)),
                &json!({ "name": form(request, "name"), "body": form_raw(request, "body"), "prerelease": form_bool(request, "prerelease") }),
            )?;
            ActionResult::refresh().with_message("Release saved.", "success")
        }
        "release.delete" => {
            let (slug, id) = (slug()?, release_id(p)?);
            github.delete(&slug.api(&format!("releases/{}", id)), None)?;
            ActionResult::navigate("releases", params(&[("repo", &slug.text())]))
                .with_message("Draft deleted.", "success")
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
        host
    }

    fn release(id: u64, tag: &str, draft: bool) -> Value {
        json!({ "id": id, "name": format!("Beacon {}", tag), "tag_name": tag, "draft": draft, "prerelease": false,
            "target_commitish": "main", "author": { "login": "octo-dev" }, "created_at": "2026-11-11T12:00:00Z",
            "published_at": if draft { Value::Null } else { json!("2026-11-01T12:00:00Z") }, "body": "## Fixed\n- Login",
            "html_url": format!("https://github.com/acme/app/releases/tag/{}", tag) })
    }

    /// Task Proxy's Release tab makes a release with its notes, as a draft when asked; a tag that can't be one is
    /// refused before anything is sent.
    #[test]
    fn a_release_is_made_with_the_notes_written_in_task_proxy() {
        let host = connected();
        host.answer(
            "POST",
            "/repos/acme/app/releases",
            201,
            json!({ "id": 9, "name": "v2.4.0", "tag_name": "v2.4.0", "draft": true, "html_url": "https://github.com/acme/app/releases/tag/v2.4.0" }),
        );
        let github = GitHub::connect(&host).unwrap().unwrap();
        let ask = CreateReleaseRequest {
            repo: String::new(),
            tag: String::from("v2.4.0"),
            name: String::new(),
            body: String::from("### Fixed\n\n- Login"),
            target: None,
            draft: true,
            prerelease: false,
        };
        let made = create(&github, &ask).unwrap();
        assert_eq!(
            made,
            CreatedRelease {
                name: "v2.4.0".into(),
                tag: "v2.4.0".into(),
                url: "https://github.com/acme/app/releases/tag/v2.4.0".into(),
                draft: true
            }
        );
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/releases").unwrap(),
            json!({ "tag_name": "v2.4.0", "name": "v2.4.0", "body": "### Fixed\n\n- Login", "draft": true, "prerelease": false })
        );
        let posts = host.sent_paths().len();
        let bad = CreateReleaseRequest {
            tag: String::from("v 2"),
            ..ask
        };
        assert!(create(&github, &bad).is_err());
        assert_eq!(host.sent_paths().len(), posts, "nothing sent");
    }

    #[test]
    fn releases_are_listed_and_open_beside_the_list() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/releases",
            200,
            json!([release(7, "v2.4.0", true), release(6, "v2.3.0", false)]),
        );
        let node = render(&host, "releases", json!({})).unwrap();
        let text = shown(&node);
        assert!(
            text.contains("Beacon v2.4.0")
                && text.contains("Draft")
                && text.contains("Not published")
                && text.contains("10 days ago"),
            "{}",
            text
        );
        assert_eq!(
            action_named(&node, "side")["params"],
            json!({ "to": "release", "repo": "acme/app", "id": "7" })
        );
        host.answer("GET", "/repos/acme/app/releases", 200, json!([]));
        assert!(
            shown(&render(&host, "releases", json!({})).unwrap())
                .contains("No releases yet. Draft the first one with New release.")
        );
    }

    #[test]
    fn a_draft_is_published_or_deleted_only_after_asking() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/releases/7",
            200,
            release(7, "v2.4.0", true),
        );
        let node = render(&host, "release", json!({ "id": "7" })).unwrap();
        assert_eq!(
            action_named(&node, "release.publish")["confirm"],
            "Publish Beacon v2.4.0? Everyone who can see acme/app sees it, and people watching it are told."
        );
        assert_eq!(
            action_named(&node, "release.delete")["confirm"],
            "Delete the draft release Beacon v2.4.0? This can't be undone."
        );
        host.answer(
            "GET",
            "/repos/acme/app/releases/6",
            200,
            release(6, "v2.3.0", false),
        );
        assert!(
            !shown(&render(&host, "release", json!({ "id": "6" })).unwrap())
                .contains("release.publish")
        );
        host.answer(
            "PATCH",
            "/repos/acme/app/releases/7",
            200,
            release(7, "v2.4.0", false),
        );
        let published = act(
            &host,
            "release",
            "release.publish",
            json!({ "repo": "acme/app", "id": "7" }),
            json!({}),
        )
        .unwrap();
        assert_eq!(published.message.unwrap().text, "Published Beacon v2.4.0.");
        assert_eq!(
            host.sent_body("PATCH", "/repos/acme/app/releases/7")
                .unwrap(),
            json!({ "draft": false })
        );
        host.answer("DELETE", "/repos/acme/app/releases/7", 204, Value::Null);
        let deleted = act(
            &host,
            "release",
            "release.delete",
            json!({ "repo": "acme/app", "id": "7" }),
            json!({}),
        )
        .unwrap();
        assert_eq!(deleted.navigate.unwrap().page, "releases");
    }

    #[test]
    fn a_new_release_gets_notes_from_github_an_ai_rewrite_and_is_made_a_draft() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/releases/latest",
            200,
            json!({ "tag_name": "v2.3.0" }),
        );
        let first = shown(&render(&host, "new-release", json!({})).unwrap());
        assert!(
            first.contains("The latest release of acme/app is v2.3.0.")
                && !first.contains("release.ai"),
            "{}",
            first
        );
        host.answer(
            "POST",
            "/repos/acme/app/releases/generate-notes",
            200,
            json!({ "name": "v2.4.0", "body": "## What's Changed\n* Fix login by @sam-lee in #9" }),
        );
        act(
            &host,
            "new-release",
            "release.notes",
            json!({ "repo": "acme/app" }),
            json!({ "tag": "v2.4.0", "target": "main", "previous": "v2.3.0" }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/releases/generate-notes")
                .unwrap(),
            json!({
                "tag_name": "v2.4.0", "target_commitish": "main", "previous_tag_name": "v2.3.0"
            })
        );
        let node = render(&host, "new-release", json!({})).unwrap();
        assert!(shown(&node).contains("Fix login by @sam-lee in #9"));
        action_named(&node, "release.ai");
        *host.ai.borrow_mut() =
            Some("## Fixed\n- Logins no longer time out on slow networks (#9)".into());
        act(
            &host,
            "new-release",
            "release.ai",
            json!({ "repo": "acme/app" }),
            json!({ "guide": "short" }),
        )
        .unwrap();
        assert!(
            host.ai_asked.borrow()[0]
                .1
                .contains("The author asks: short")
        );
        assert!(
            shown(&render(&host, "new-release", json!({})).unwrap())
                .contains("Logins no longer time out")
        );
        let create = action_named(
            &render(&host, "new-release", json!({})).unwrap(),
            "release.create",
        );
        assert!(create["confirm"].as_str().unwrap().contains("draft"));
        host.answer("POST", "/repos/acme/app/releases", 201, json!({ "id": 8 }));
        let made = act(
            &host,
            "new-release",
            "release.create",
            json!({ "repo": "acme/app" }),
            json!({
                "tag": "v2.4.0", "target": "main", "name": "", "body": "Notes", "prerelease": false
            }),
        )
        .unwrap();
        assert_eq!(
            host.sent_body("POST", "/repos/acme/app/releases").unwrap(),
            json!({
                "tag_name": "v2.4.0", "name": "v2.4.0", "body": "Notes", "draft": true, "prerelease": false, "target_commitish": "main"
            })
        );
        assert_eq!(made.navigate.unwrap().params["id"], "8");
        assert!(
            !host.store.borrow().contains_key("releaseDraft:acme/app"),
            "the notes written here are cleared once used"
        );
    }

    #[test]
    fn a_repository_without_releases_says_so() {
        let host = connected();
        host.answer(
            "GET",
            "/repos/acme/app/releases/latest",
            404,
            json!({ "message": "Not Found" }),
        );
        assert!(
            shown(&render(&host, "new-release", json!({})).unwrap())
                .contains("acme/app has no releases yet.")
        );
    }
}
