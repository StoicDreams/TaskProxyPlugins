//! Commits linked to Jira issues (spec 0.1.6's `tickets`): the user's open issues for the Git Controller's ticket
//! picker, named in a commit message by their key (Jira links a commit naming an issue's key), and a comment on an
//! issue once a commit made for it is pushed.

use crate::adf;
use crate::client::{Jira, encode};
use taskproxy_plugin_sdk::{
    Error, Result, Ticket, TicketCommentRequest, TicketCommitRequest, TicketMove,
    TicketMovesRequest, TicketTimeRequest, TicketsRequest, Value, json,
};

/// The most issues listed.
const MOST: usize = 50;

/// A search's words as JQL text, quotes and backslashes escaped.
fn text_clause(search: &str) -> Option<String> {
    let search = search.trim();
    if search.is_empty() {
        return None;
    }
    let escaped = search.replace('\\', "\\\\").replace('"', "\\\"");
    Some(format!("text ~ \"{escaped}*\""))
}

/// An issue key typed (`PROJ-12`, any case), as Jira writes keys: a project key, a hyphen, a number.
pub fn typed_key(search: &str) -> Option<String> {
    let search = search.trim();
    let (project, number) = search.split_once('-')?;
    let valid = project
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && project
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit());
    valid.then(|| search.to_uppercase())
}

/// The JQL for the user's open issues matching `search` (`everyone`'s, not only the user's).
pub fn jql(search: &str, everyone: bool) -> String {
    let whose = if everyone {
        ""
    } else {
        "assignee = currentUser() AND "
    };
    match text_clause(search) {
        Some(text) => format!("{whose}statusCategory != Done AND {text} ORDER BY updated DESC"),
        None => format!("{whose}statusCategory != Done ORDER BY updated DESC"),
    }
}

pub fn list(jira: &Jira, request: &TicketsRequest) -> Result<Vec<Ticket>> {
    let found = jira.post("search/jql", &json!({ "jql": jql(&request.search, request.everyone), "maxResults": MOST, "fields": ["summary"] }))?;
    let ticket = |issue: &Value| {
        let key = issue.get("key")?.as_str()?.to_string();
        let title = issue
            .pointer("/fields/summary")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Some(Ticket {
            url: jira.browse_url(&key),
            reference: key.clone(),
            key,
            title,
        })
    };
    let mut tickets: Vec<Ticket> = found
        .get("issues")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(ticket)
        .collect();
    // An issue key typed finds that issue too, whoever's it is and whatever its state; one that doesn't exist (or
    // can't be seen) is left out rather than failing the search
    if let Some(key) = typed_key(&request.search)
        && !tickets.iter().any(|t| t.key == key)
        && let Ok(issue) = jira.get(&format!("issue/{}?fields=summary", encode(&key)))
        && let Some(found) = ticket(&issue)
    {
        tickets.insert(0, found);
    }
    Ok(tickets)
}

/// The comment noting a pushed commit: its short id (linked when its address is known), branch and message.
pub fn comment_text(request: &TicketCommitRequest) -> String {
    let short: String = request.commit.chars().take(7).collect();
    let id = match &request.url {
        Some(url) if !url.is_empty() => format!("[{short}]({url})"),
        _ => format!("`{short}`"),
    };
    let branch = if request.branch.is_empty() {
        String::new()
    } else {
        format!(" on `{}`", request.branch)
    };
    format!("Commit {id}{branch}:\n\n{}", request.message.trim())
}

pub fn commit(jira: &Jira, request: &TicketCommitRequest) -> Result<()> {
    jira.post(
        &format!("issue/{}/comment", encode(&request.key)),
        &json!({ "body": adf::from_markdown(&comment_text(request)) }),
    )?;
    if let Some(to) = request.move_to.as_deref().filter(|to| !to.is_empty()) {
        jira.post(
            &format!("issue/{}/transitions", encode(&request.key)),
            &json!({ "transition": { "id": to } }),
        )?;
    }
    Ok(())
}

/// The issue's transitions open to the user now, named by the status each goes to.
pub fn moves(jira: &Jira, request: &TicketMovesRequest) -> Result<Vec<TicketMove>> {
    let found = jira.get(&format!("issue/{}/transitions", encode(&request.key)))?;
    Ok(found
        .get("transitions")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter_map(|t| {
            let id = t.get("id")?.as_str()?.to_string();
            let name = t
                .pointer("/to/name")
                .or_else(|| t.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_string();
            Some(TicketMove { id, name })
        })
        .collect())
}

/// When work started, as Jira's worklogs take it (`2026-12-07T09:30:00.000+0000`).
pub fn jira_time(ms: u64) -> String {
    let secs = ms / 1000;
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // (Days since 1970 to a date, Howard Hinnant's civil-from-days)
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000+0000",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Adds a comment, its markdown as Jira's document.
pub fn comment(jira: &Jira, request: &TicketCommentRequest) -> Result<()> {
    if request.text.trim().is_empty() {
        return Err(Error(String::from("The comment is empty.")));
    }
    jira.post(
        &format!("issue/{}/comment", encode(&request.key)),
        &json!({ "body": adf::from_markdown(request.text.trim()) }),
    )?;
    Ok(())
}

pub fn log_time(jira: &Jira, request: &TicketTimeRequest) -> Result<()> {
    if request.seconds < 60 {
        return Err(Error(String::from("Jira logs a minute or more.")));
    }
    let mut body =
        json!({ "timeSpentSeconds": request.seconds, "started": jira_time(request.started) });
    if !request.comment.trim().is_empty() {
        body["comment"] = adf::from_markdown(request.comment.trim());
    }
    // (The remaining estimate lowered by the time, or left as it is, as the user chose: spec 0.1.7)
    let adjust = if request.lower_remaining {
        "auto"
    } else {
        "leave"
    };
    jira.post(
        &format!(
            "issue/{}/worklog?adjustEstimate={adjust}",
            encode(&request.key)
        ),
        &body,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn an_agents_comment_is_added_as_jiras_document() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "/rest/api/3/issue/PROJ-1/comment",
            201,
            json!({ "id": "1" }),
        );
        let jira = Jira::connect(&host).unwrap().unwrap();
        assert!(
            comment(
                &jira,
                &TicketCommentRequest {
                    key: String::from("PROJ-1"),
                    text: String::from("  ")
                }
            )
            .is_err()
        );
        comment(
            &jira,
            &TicketCommentRequest {
                key: String::from("PROJ-1"),
                text: String::from("The **login** fix is in review."),
            },
        )
        .unwrap();
        let body: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(body["body"]["type"], "doc");
    }

    #[test]
    fn time_is_logged_to_the_issue() {
        assert_eq!(jira_time(1_796_637_323_000), "2026-12-07T09:55:23.000+0000");
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "/rest/api/3/issue/PROJ-1/worklog",
            201,
            json!({ "id": "1" }),
        );
        let jira = Jira::connect(&host).unwrap().unwrap();
        assert!(
            log_time(
                &jira,
                &TicketTimeRequest {
                    key: String::from("PROJ-1"),
                    seconds: 30,
                    ..Default::default()
                }
            )
            .is_err()
        );
        log_time(
            &jira,
            &TicketTimeRequest {
                key: String::from("PROJ-1"),
                seconds: 5400,
                started: 1_796_637_323_000,
                comment: String::from("Login fix"),
                lower_remaining: true,
            },
        )
        .unwrap();
        {
            let sent = host.sent.borrow();
            let body: Value =
                serde_json::from_str(sent.last().unwrap().body.as_deref().unwrap()).unwrap();
            assert_eq!(
                (body["timeSpentSeconds"].as_u64(), body["started"].as_str()),
                (Some(5400), Some("2026-12-07T09:55:23.000+0000"))
            );
            assert_eq!(body["comment"]["type"], "doc");
            assert!(
                sent.last()
                    .unwrap()
                    .url
                    .ends_with("/worklog?adjustEstimate=auto"),
                "the remaining estimate lowered"
            );
        }
        log_time(
            &jira,
            &TicketTimeRequest {
                key: String::from("PROJ-1"),
                seconds: 600,
                lower_remaining: false,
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
                .ends_with("/worklog?adjustEstimate=leave"),
            "left as it is"
        );
    }

    #[test]
    fn an_issue_moves_where_its_transitions_go_once_its_commit_is_noted() {
        let host = FakeHost::connected();
        host.answer("GET", "/rest/api/3/issue/PROJ-1/transitions", 200, json!({ "transitions": [{ "id": "31", "name": "Review", "to": { "name": "In Review" } }, { "id": "41", "name": "Done" }] }));
        host.answer(
            "POST",
            "/rest/api/3/issue/PROJ-1/comment",
            201,
            json!({ "id": "9" }),
        );
        host.answer(
            "POST",
            "/rest/api/3/issue/PROJ-1/transitions",
            204,
            Value::Null,
        );
        let jira = Jira::connect(&host).unwrap().unwrap();
        let found = moves(
            &jira,
            &TicketMovesRequest {
                key: String::from("PROJ-1"),
            },
        )
        .unwrap();
        assert_eq!(
            found,
            vec![
                TicketMove {
                    id: String::from("31"),
                    name: String::from("In Review")
                },
                TicketMove {
                    id: String::from("41"),
                    name: String::from("Done")
                }
            ]
        );
        commit(
            &jira,
            &TicketCommitRequest {
                key: String::from("PROJ-1"),
                commit: String::from("0123456"),
                move_to: Some(String::from("31")),
                ..Default::default()
            },
        )
        .unwrap();
        let sent = host.sent.borrow();
        let last = sent.last().unwrap();
        assert!(
            last.url.ends_with("/issue/PROJ-1/transitions"),
            "{}",
            last.url
        );
        let body: Value = serde_json::from_str(last.body.as_deref().unwrap()).unwrap();
        assert_eq!(body["transition"]["id"], "31");
    }

    #[test]
    fn the_users_open_issues_are_searched() {
        assert_eq!(
            jql("", false),
            "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
        );
        assert_eq!(
            jql("login \"bug\"", false),
            "assignee = currentUser() AND statusCategory != Done AND text ~ \"login \\\"bug\\\"*\" ORDER BY updated DESC"
        );
        assert!(
            !jql("login-page", false).contains("key ="),
            "a key is looked up on its own"
        );
        assert_eq!(typed_key("proj-12"), Some(String::from("PROJ-12")));
        assert_eq!(typed_key("login-page"), None);
        assert_eq!(typed_key("A_B2-7"), Some(String::from("A_B2-7")));
        assert_eq!(typed_key("-12"), None);
        assert_eq!(
            jql("checkout", true),
            "statusCategory != Done AND text ~ \"checkout*\" ORDER BY updated DESC",
            "everyone's"
        );
    }

    /// A key typed finds that issue whoever's it is; a key that doesn't exist leaves the search as it was.
    #[test]
    fn a_typed_key_finds_its_issue_and_a_missing_one_fails_nothing() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "/rest/api/3/search/jql",
            200,
            json!({ "issues": [] }),
        );
        host.answer(
            "GET",
            "/rest/api/3/issue/OTHER-5?fields=summary",
            200,
            json!({ "key": "OTHER-5", "fields": { "summary": "Their bug" } }),
        );
        let jira = Jira::connect(&host).unwrap().unwrap();
        let found = list(
            &jira,
            &TicketsRequest {
                search: String::from("other-5"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            found.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(),
            ["OTHER-5"]
        );
        assert!(
            list(
                &jira,
                &TicketsRequest {
                    search: String::from("PROJ-9999"),
                    ..Default::default()
                }
            )
            .unwrap()
            .is_empty()
        );
    }

    #[test]
    fn open_issues_are_listed_and_a_pushed_commit_noted() {
        let host = FakeHost::connected();
        host.answer(
            "POST",
            "/rest/api/3/search/jql",
            200,
            json!({ "issues": [{ "key": "PROJ-1", "fields": { "summary": "Fix the login" } }] }),
        );
        host.answer(
            "POST",
            "/rest/api/3/issue/PROJ-1/comment",
            201,
            json!({ "id": "9" }),
        );
        let jira = Jira::connect(&host).unwrap().unwrap();
        let tickets = list(
            &jira,
            &TicketsRequest {
                search: String::from("login"),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tickets.len(), 1);
        assert_eq!(
            (
                tickets[0].key.as_str(),
                tickets[0].reference.as_str(),
                tickets[0].title.as_str()
            ),
            ("PROJ-1", "PROJ-1", "Fix the login")
        );
        assert!(tickets[0].url.ends_with("/browse/PROJ-1"));
        let request = TicketCommitRequest {
            key: String::from("PROJ-1"),
            branch: String::from("main"),
            commit: String::from("0123456789abcdef"),
            message: String::from("PROJ-1 Fix the login"),
            url: Some(String::from(
                "https://github.com/acme/shop/commit/0123456789abcdef",
            )),
            ..Default::default()
        };
        assert_eq!(
            comment_text(&request),
            "Commit [0123456](https://github.com/acme/shop/commit/0123456789abcdef) on `main`:\n\nPROJ-1 Fix the login"
        );
        commit(&jira, &request).unwrap();
        let sent = host.sent.borrow();
        let body: Value =
            serde_json::from_str(sent.last().unwrap().body.as_deref().unwrap()).unwrap();
        assert_eq!(body["body"]["type"], "doc");
    }
}
