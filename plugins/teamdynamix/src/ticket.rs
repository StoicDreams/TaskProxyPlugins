//! One ticket, opened beside My Tickets: its fields, description and feed, a comment added, its status changed in
//! place, and the header's timer started on it.
use crate::client::Tdx;
use crate::{open_button, plain, reference, ticket_id};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Field, FieldKind, Node};
use taskproxy_plugin_sdk::*;

/// A ticket's id from params, as a number or the text an address gives (`12345`, `TDX#12345`).
pub fn id_param(params: &Map<String, Value>) -> Result<u64> {
    let id = params.get("id");
    id.and_then(Value::as_u64)
        .or_else(|| id.and_then(Value::as_str).and_then(ticket_id))
        .ok_or_else(|| Error::new("Which ticket?"))
}

/// Adds an entry to a ticket's feed: a comment as plain text, everyone in the ticket's audience able to see it, and
/// the status it moves to, if any.
pub fn note(tdx: &Tdx, id: u64, comments: &str, status: Option<u64>) -> Result<()> {
    let mut entry = json!({ "Comments": comments, "IsPrivate": false, "IsRichHtml": false });
    if let Some(status) = status {
        entry["NewStatusID"] = json!(status);
    }
    tdx.post(tdx.app(&format!("tickets/{id}/feed")), &entry)?;
    Ok(())
}

/// The application's active statuses: id and name.
pub fn statuses(tdx: &Tdx) -> Result<Vec<(u64, String)>> {
    let found = tdx.get(tdx.app("tickets/statuses"))?;
    Ok(found
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| s["IsActive"] != false)
        .filter_map(|s| Some((s["ID"].as_u64()?, s["Name"].as_str()?.to_string())))
        .collect())
}

/// When a feed entry or ticket was written, as `2026-12-01 15:04`.
fn when(value: &Value) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .replace('T', " ")
        .chars()
        .take(16)
        .collect()
}

/// The ticket page.
pub fn page(host: &dyn Host, tdx: &Tdx, params: &Map<String, Value>) -> Result<Node> {
    let id = id_param(params)?;
    let ticket = tdx.get(tdx.app(&format!("tickets/{id}")))?;
    let text = |name: &str| {
        ticket[name]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let title = text("Title").unwrap_or_default();
    let mut tools = vec![open_button(&tdx.ticket_url(id))];
    // (The header's timer on this ticket, where Task Proxy has it: spec 0.1.7)
    if host_supports(host, "0.1.7") {
        tools.push(ui::button(
            Action::host(
                "Start Timer",
                HostAction::TimerStart {
                    key: id.to_string(),
                    title: format!("{} {title}", reference(id)),
                },
            )
            .icon("clock"),
            "",
        ));
    }
    tools.push(ui::button(
        Action::new("refresh", "Refresh").icon("refresh"),
        "",
    ));
    let status = Node::Select {
        text: text("StatusName").unwrap_or_else(|| String::from("Unknown")),
        theme: String::from("info"),
        options: Action::new(
            "status.options",
            format!("Change {}'s status", reference(id)),
        )
        .param("id", id),
        action: Action::new("status.set", format!("Change {}'s status", reference(id)))
            .param("id", id),
    };
    let properties = Node::Properties {
        items: vec![
            ui::property("Status", status),
            ui::property(
                "Priority",
                ui::text(text("PriorityName").unwrap_or_else(|| String::from("None"))),
            ),
            ui::property(
                "Requestor",
                ui::text(text("RequestorName").unwrap_or_else(|| String::from("Nobody"))),
            ),
            ui::property(
                "Responsible",
                ui::text(
                    text("ResponsibleFullName")
                        .or_else(|| text("ResponsibleGroupName"))
                        .unwrap_or_else(|| String::from("Unassigned")),
                ),
            ),
            ui::property("Type", ui::text(text("TypeName").unwrap_or_default())),
        ],
    };
    let description = plain(ticket["Description"].as_str().unwrap_or_default());
    let comment = ui::form(
        vec![
            Field::new(FieldKind::Textarea, "comments", "Comment")
                .required()
                .placeholder("Seen by everyone on the ticket"),
        ],
        Action::new("comment.add", "Comment")
            .param("id", id)
            .icon("send"),
    );
    // (A feed TeamDynamix can't give still leaves the ticket shown)
    let feed = match tdx.get(tdx.app(&format!("tickets/{id}/feed"))) {
        Ok(feed) => {
            let entries: Vec<Node> = feed
                .as_array()
                .into_iter()
                .flatten()
                .take(crate::MOST)
                .map(|entry| {
                    let private = if entry["IsPrivate"] == true {
                        " (private)"
                    } else {
                        ""
                    };
                    ui::stack(vec![
                        ui::muted(format!(
                            "{}, {}{private}",
                            entry["CreatedFullName"].as_str().unwrap_or("Someone"),
                            when(&entry["CreatedDate"])
                        )),
                        ui::text(plain(entry["Body"].as_str().unwrap_or_default())),
                    ])
                })
                .collect();
            if entries.is_empty() {
                vec![ui::empty("No updates yet.")]
            } else {
                entries
            }
        }
        Err(err) => vec![ui::notice(err.0, "warning")],
    };
    let mut nodes = vec![
        ui::heading(format!("{} {title}", reference(id)), 2),
        ui::toolbar(tools),
        properties,
        ui::heading("Description", 3),
        if description.is_empty() {
            ui::muted("No description.")
        } else {
            ui::text(description)
        },
        ui::heading("Comment", 3),
        comment,
        ui::heading("Feed", 3),
    ];
    nodes.extend(feed);
    Ok(ui::stack(nodes))
}

/// The ticket's actions: its status's choices and change, and a comment added.
pub fn action(tdx: &Tdx, request: &ActionRequest) -> Result<Option<ActionResult>> {
    match request.action.as_str() {
        "status.options" => Ok(Some(ActionResult::options(
            statuses(tdx)?
                .into_iter()
                .map(|(id, name)| Choice::new(id.to_string(), name))
                .collect(),
        ))),
        "status.set" => {
            let id = id_param(&request.params)?;
            let status = request
                .form
                .get("value")
                .and_then(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .ok_or_else(|| Error::new("Choose a status."))?;
            note(tdx, id, "", Some(status))?;
            Ok(Some(ActionResult::refresh().with_message(
                format!("{}'s status changed.", reference(id)),
                "success",
            )))
        }
        "comment.add" => {
            let id = id_param(&request.params)?;
            let comments = request
                .form
                .get("comments")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .ok_or_else(|| Error::new("Write a comment first."))?;
            note(tdx, id, comments, None)?;
            Ok(Some(
                ActionResult::refresh().with_message("Comment added.", "success"),
            ))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TeamDynamixPlugin;
    use crate::testing::FakeHost;
    use taskproxy_plugin_sdk::Plugin;

    fn ticket_host() -> FakeHost {
        let host = FakeHost::signed_in();
        host.answer(
            "GET",
            "42/tickets/7",
            200,
            json!({ "ID": 7, "Title": "Printer offline", "StatusID": 2, "StatusName": "In Process", "PriorityName": "High", "RequestorName": "Lee Park", "ResponsibleFullName": "Sam Diaz", "TypeName": "Hardware", "Description": "<p>The <b>3rd floor</b> printer &amp; scanner</p>" }),
        );
        host.answer("GET", "42/tickets/7/feed", 200, json!([{ "CreatedFullName": "Lee Park", "CreatedDate": "2026-12-01T15:04:05Z", "Body": "Still down<br>since Monday", "IsPrivate": false }]));
        host
    }

    fn render(host: &FakeHost) -> String {
        serde_json::to_string(
            &TeamDynamixPlugin
                .render(
                    host,
                    RenderRequest {
                        page: String::from("ticket"),
                        params: json!({ "id": "7" }).as_object().cloned().unwrap(),
                    },
                )
                .unwrap(),
        )
        .unwrap()
    }

    /// The ticket shows its fields, its description and feed as text, and Start Timer where Task Proxy has it.
    #[test]
    fn a_ticket_shows_its_fields_description_and_feed() {
        let host = ticket_host();
        let shown = render(&host);
        for want in [
            "TDX#7 Printer offline",
            "In Process",
            "High",
            "Lee Park",
            "Sam Diaz",
            "Hardware",
            "The 3rd floor printer & scanner",
            "Still down\\nsince Monday",
            "Lee Park, 2026-12-01 15:04",
            "https://tdx.example.edu/TDNext/Apps/42/Tickets/TicketDet?TicketID=7",
        ] {
            assert!(shown.contains(want), "{want} in {shown}");
        }
        assert!(
            !shown.contains("<b>") && !shown.contains("timer.start"),
            "{shown}"
        );
        *host.spec.borrow_mut() = Some(String::from("0.1.7"));
        let shown = render(&host);
        assert!(
            shown.contains(r#""type":"timer.start","key":"7","title":"TDX#7 Printer offline""#),
            "{shown}"
        );
    }

    /// A comment goes to the feed as plain text everyone on the ticket sees; an empty one isn't sent.
    #[test]
    fn a_comment_is_added_to_the_feed() {
        let host = ticket_host();
        host.answer("POST", "42/tickets/7/feed", 200, json!({ "ID": 1 }));
        let ask = |form: Value| ActionRequest {
            page: String::from("ticket"),
            action: String::from("comment.add"),
            params: json!({ "id": 7 }).as_object().cloned().unwrap(),
            form: form.as_object().cloned().unwrap(),
            ..Default::default()
        };
        let done = TeamDynamixPlugin
            .action(&host, ask(json!({ "comments": " Replaced the <toner> " })))
            .unwrap();
        assert!(done.refresh);
        let last = host.sent.borrow().last().unwrap().clone();
        assert!(
            last.url.ends_with("/TDWebApi/api/42/tickets/7/feed"),
            "{}",
            last.url
        );
        assert_eq!(
            serde_json::from_str::<Value>(last.body.as_deref().unwrap()).unwrap(),
            json!({ "Comments": "Replaced the <toner>", "IsPrivate": false, "IsRichHtml": false })
        );
        let before = host.sent.borrow().len();
        assert!(
            TeamDynamixPlugin
                .action(&host, ask(json!({ "comments": "  " })))
                .is_err()
        );
        assert_eq!(host.sent.borrow().len(), before);
    }

    /// The status select offers the application's active statuses, and one chosen is set through the feed.
    #[test]
    fn a_tickets_status_is_changed_in_place() {
        let host = ticket_host();
        host.answer("GET", "42/tickets/statuses", 200, json!([{ "ID": 1, "Name": "New", "IsActive": true }, { "ID": 2, "Name": "In Process", "IsActive": true }, { "ID": 9, "Name": "Old", "IsActive": false }, { "ID": 3, "Name": "Resolved", "IsActive": true }]));
        host.answer("POST", "42/tickets/7/feed", 200, json!({ "ID": 1 }));
        let ask = |action: &str, form: Value| ActionRequest {
            page: String::from("ticket"),
            action: action.to_string(),
            params: json!({ "id": 7 }).as_object().cloned().unwrap(),
            form: form.as_object().cloned().unwrap(),
            ..Default::default()
        };
        let offered = TeamDynamixPlugin
            .action(&host, ask("status.options", json!({})))
            .unwrap()
            .options
            .unwrap();
        assert_eq!(
            offered
                .iter()
                .map(|c| (c.value.as_str(), c.label.as_str()))
                .collect::<Vec<_>>(),
            [("1", "New"), ("2", "In Process"), ("3", "Resolved")]
        );
        assert!(
            TeamDynamixPlugin
                .action(&host, ask("status.set", json!({ "value": "3" })))
                .unwrap()
                .refresh
        );
        let body: Value =
            serde_json::from_str(host.sent.borrow().last().unwrap().body.as_deref().unwrap())
                .unwrap();
        assert_eq!(body["NewStatusID"], 3);
        assert!(
            TeamDynamixPlugin
                .action(&host, ask("status.set", json!({})))
                .is_err(),
            "a status is chosen"
        );
    }
}
