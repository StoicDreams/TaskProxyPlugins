//! The card under the Git Controller's branch picker: the branch's pull request, with its state, checks, and review,
//! and, when the branch starts with an issue's number, that issue with a button that adds `Fixes #N` to the commit
//! message.
use crate::cache;
use crate::client::{GitHub, Problem, problem};
use crate::go_to;
use crate::pulls::{PULL_FIELDS, branch_pull, checks_badge, review_badge};
use crate::repo::{self, Context};
use crate::util::{branch_issue, text};
use taskproxy_plugin_sdk::ui::{self, Node};
use taskproxy_plugin_sdk::{Map, Result, json};

pub fn branch_info(github: &GitHub, branch: &str) -> Result<Option<Node>> {
    let Ok(context) = repo::context(github.host, &Map::new()) else {
        return Ok(None);
    };
    // The card is about the selected repo's branch, so it reads that repo, when it is on GitHub.
    let Some(selected) = context.all.iter().find(|found| found.selected).cloned() else {
        return Ok(None);
    };
    let context = Context {
        repo: selected,
        all: context.all,
    };
    match card(github, &context, branch) {
        Err(error) if problem(&error) == Problem::Settings => {
            Ok(Some(ui::notice(error.0, "warning")))
        }
        Err(error) => Err(error),
        Ok(children) => Ok(children.map(ui::stack)),
    }
}

fn card(github: &GitHub, context: &Context, branch: &str) -> Result<Option<Vec<Node>>> {
    let head = context.slug().clone();
    let info = cache::repo_info(github, &head)?;
    if branch == info.default_branch {
        return Ok(None);
    }
    // A fork's pull requests and issues are its parent's.
    let home = info.parent.clone().unwrap_or_else(|| head.clone());
    let found = branch_pull(github, &head, branch, "BranchPullRequest", "", PULL_FIELDS)?;
    let mut children = Vec::new();
    match found {
        Some((slug, pull)) => {
            let pull = &pull;
            let n = text(pull, "/number");
            let (state, state_theme) = match (
                text(pull, "/state").as_str(),
                pull.get("isDraft") == Some(&json!(true)),
            ) {
                ("MERGED", _) => ("Merged", "primary"),
                ("CLOSED", _) => ("Closed", "secondary"),
                (_, true) => ("Draft", "secondary"),
                _ => ("Open", "success"),
            };
            let mut row = vec![
                ui::badge(state, state_theme),
                ui::link(
                    format!("#{} {}", n, text(pull, "/title")),
                    go_to(
                        format!("Open #{}", n),
                        "pull",
                        &[("repo", &slug.text()), ("number", &n)],
                    ),
                ),
            ];
            if text(pull, "/state") == "OPEN" {
                let (checks, checks_theme) = checks_badge(pull);
                let (review, review_theme) = review_badge(pull);
                row.push(ui::badge(checks, checks_theme));
                row.push(ui::badge(review, review_theme));
            }
            children.push(ui::row(row));
        }
        None => children.push(ui::row(vec![
            ui::muted("No pull request for this branch."),
            ui::link(
                "New pull request",
                go_to("New pull request", "new-pull", &[("repo", &head.text())]),
            ),
        ])),
    }
    if let Some(n) = branch_issue(branch) {
        match github.get(&home.api(&format!("issues/{}", n))) {
            Ok(issue) if issue.get("pull_request").is_none() => {
                let closed = text(&issue, "/state") == "closed";
                children.push(ui::row(vec![
                    ui::badge(
                        if closed { "Closed" } else { "Open" },
                        if closed { "secondary" } else { "success" },
                    ),
                    ui::link(
                        format!("#{} {}", n, text(&issue, "/title")),
                        go_to(
                            format!("Open #{}", n),
                            "issue",
                            &[("repo", &home.text()), ("number", &n.to_string())],
                        ),
                    ),
                    // A commit merged into the parent closes the parent's issue with the plain line.
                    if home == head {
                        crate::issues::fixes_button(context, n)
                    } else {
                        crate::issues::fixes_button_for(&format!("Fixes #{}", n))
                    },
                ]));
            }
            Ok(_) => {}
            Err(error) if error.0.starts_with(crate::client::NOT_FOUND) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Some(children))
}

#[cfg(test)]
mod tests {
    use crate::GitHubPlugin;
    use crate::tests::{FakeHost, shown};
    use taskproxy_plugin_sdk::{BranchInfoRequest, Plugin, Value, json};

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

    fn card(host: &FakeHost, branch: &str) -> Option<Value> {
        GitHubPlugin
            .branch_info(
                host,
                BranchInfoRequest {
                    branch: branch.into(),
                },
            )
            .unwrap()
            .map(|node| serde_json::to_value(node).unwrap())
    }

    #[test]
    fn the_card_shows_the_branchs_pull_request_and_issue() {
        let host = connected();
        host.answer_when("POST", "/graphql", "BranchPullRequest", 200, json!({ "data": { "repository": { "pullRequests": { "nodes": [{
            "number": 9, "title": "Fix the login timeout", "state": "OPEN", "isDraft": false, "reviewDecision": "APPROVED",
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "PENDING" } } }] }
        }] } } } }));
        host.answer(
            "GET",
            "/repos/acme/app/issues/12",
            200,
            json!({ "number": 12, "title": "Login times out", "state": "open" }),
        );
        let node = card(&host, "12-fix-login").unwrap();
        let text = shown(&node);
        for expected in [
            "#9 Fix the login timeout",
            "Checks running",
            "Approved",
            "#12 Login times out",
        ] {
            assert!(text.contains(expected), "{} in {}", expected, text);
        }
        let fixes = crate::tests::actions(&node)
            .into_iter()
            .find(|a| a["host"]["type"] == "git.commitMessage")
            .unwrap();
        assert_eq!(fixes["host"]["text"], "Fixes #12");
        assert_eq!(
            host.sent_body("POST", "/graphql").unwrap()["variables"]["branch"],
            "12-fix-login"
        );
    }

    #[test]
    fn a_branch_without_a_pull_request_offers_one_and_the_default_branch_has_no_card() {
        let host = connected();
        host.answer_when(
            "POST",
            "/graphql",
            "BranchPullRequest",
            200,
            json!({ "data": { "repository": { "pullRequests": { "nodes": [] } } } }),
        );
        let text = shown(&card(&host, "spike").unwrap());
        assert!(
            text.contains("No pull request for this branch.") && text.contains("new-pull"),
            "{}",
            text
        );
        assert!(card(&host, "main").is_none());
        // An issue number that isn't an issue leaves it out.
        host.answer(
            "GET",
            "/repos/acme/app/issues/404",
            404,
            json!({ "message": "Not Found" }),
        );
        assert!(!shown(&card(&host, "404-gone").unwrap()).contains("Fixes"));
    }
}
