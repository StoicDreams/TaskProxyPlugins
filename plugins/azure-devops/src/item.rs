//! One work item, opened beside My Work Items or the sprint board: its state and assignee changed in place, and its
//! estimates and story points (or effort, or size, as its process has them) edited where they show.
use crate::board::{default_team, hours_text};
use crate::client::{AzureDevOps, Repo, encode};
use crate::open;
use std::collections::HashSet;
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Field, FieldKind, Node, Property};
use taskproxy_plugin_sdk::*;

/// The estimates in hours, by field and label.
pub const ESTIMATES: [(&str, &str); 3] = [
    (
        "Microsoft.VSTS.Scheduling.OriginalEstimate",
        "Original Estimate",
    ),
    ("Microsoft.VSTS.Scheduling.RemainingWork", "Remaining Work"),
    ("Microsoft.VSTS.Scheduling.CompletedWork", "Completed Work"),
];

/// How big a work item is, as each process names it: Agile's story points, Scrum's effort, CMMI's size.
pub const SIZES: [(&str, &str); 3] = [
    ("Microsoft.VSTS.Scheduling.StoryPoints", "Story Points"),
    ("Microsoft.VSTS.Scheduling.Effort", "Effort"),
    ("Microsoft.VSTS.Scheduling.Size", "Size"),
];

/// A work item's id from params, as a number or the text an address gives.
pub fn id_param(params: &Map<String, Value>) -> Result<u64> {
    let id = params.get("id");
    id.and_then(Value::as_u64)
        .or_else(|| {
            id.and_then(Value::as_str)
                .and_then(|s| s.trim_start_matches("AB#").parse().ok())
        })
        .ok_or_else(|| Error::new("Which work item?"))
}

fn label_of(field: &str) -> Option<&'static str> {
    ESTIMATES
        .iter()
        .chain(SIZES.iter())
        .find(|(f, _)| *f == field)
        .map(|(_, label)| *label)
}

/// A number field's value as shown: hours for an estimate, else the number.
fn value_text(field: &str, value: Option<f64>) -> String {
    match value {
        None => String::from("Not set"),
        Some(v) if ESTIMATES.iter().any(|(f, _)| *f == field) => hours_text(v),
        Some(v) => {
            let v = (v * 100.0).round() / 100.0;
            if v.fract() == 0.0 {
                format!("{}", v as i64)
            } else {
                format!("{v}")
            }
        }
    }
}

/// A number field shown with its value, and changed by a form opened from its label.
fn number_property(id: u64, field: &str, label: &str, value: Option<f64>) -> Property {
    let unit = if ESTIMATES.iter().any(|(f, _)| *f == field) {
        "Hours"
    } else {
        "Points"
    };
    let edit = Node::Form {
        fields: vec![
            Field::new(FieldKind::Number, "value", label)
                .value(value.map(|v| json!(v)).unwrap_or_else(|| json!("")))
                .placeholder(unit),
        ],
        submit: Action::new("field.save", format!("Save {label}"))
            .param("id", id)
            .param("field", field)
            .param("set", value.is_some())
            .icon("save"),
        cancel: None,
        buttons: Vec::new(),
        children: Vec::new(),
        inline: true,
        changed: None,
    };
    Property {
        label: label.to_string(),
        value: ui::text(value_text(field, value)),
        edit: Some(edit),
        action: None,
    }
}

/// The work item page.
pub fn page(az: &AzureDevOps, repo: &Repo, request: &RenderRequest) -> Result<Node> {
    let id = id_param(&request.params)?;
    let item = az.get(repo.api(&format!("wit/workitems/{id}")))?;
    let f = &item["fields"];
    let text = |name: &str| f[name].as_str().unwrap_or_default().to_string();
    let kind = text("System.WorkItemType");
    // (The fields its type has, so an estimate not yet set still shows to be set; one set shows even if this fails)
    let has: HashSet<String> = if kind.is_empty() {
        HashSet::new()
    } else {
        az.get(repo.api(&format!("wit/workitemtypes/{}/fields", encode(&kind))))
            .map(|found| {
                found["value"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|x| x["referenceName"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let assigned = f["System.AssignedTo"]["displayName"]
        .as_str()
        .or_else(|| f["System.AssignedTo"].as_str())
        .unwrap_or("Unassigned")
        .to_string();
    let mut items = vec![
        ui::property("Type", ui::text(kind.clone())),
        ui::property(
            "State",
            Node::Select {
                text: text("System.State"),
                theme: String::from("info"),
                options: Action::new("state.options", format!("Change AB#{id}'s state"))
                    .param("id", id),
                action: Action::new("state.set", format!("Change AB#{id}'s state")).param("id", id),
            },
        ),
        ui::property(
            "Assigned To",
            Node::Select {
                text: assigned,
                theme: String::new(),
                options: Action::new("assignee.options", format!("Assign AB#{id}")).param("id", id),
                action: Action::new("assignee.set", format!("Assign AB#{id}")).param("id", id),
            },
        ),
    ];
    for (field, label) in ESTIMATES.iter().chain(SIZES.iter()) {
        let value = f[*field].as_f64();
        if value.is_some() || has.contains(*field) {
            items.push(number_property(id, field, label, value));
        }
    }
    Ok(ui::stack(vec![
        ui::heading(format!("AB#{id} {}", text("System.Title")), 2),
        ui::toolbar(vec![open(
            &repo.web(&format!("_workitems/edit/{id}")),
            "Open in Azure DevOps",
        )]),
        Node::Properties { items },
    ]))
}

/// The work item's actions: opening it beside the page, its assignee's choices and change, and a number field saved.
pub fn action(
    az: &AzureDevOps,
    repo: &Repo,
    request: &ActionRequest,
) -> Result<Option<ActionResult>> {
    match request.action.as_str() {
        "item.open" => {
            let id = id_param(&request.params)?;
            Ok(Some(
                ActionResult::navigate(
                    "item",
                    json!({ "id": id }).as_object().cloned().unwrap_or_default(),
                )
                .beside(),
            ))
        }
        "assignee.options" => {
            let team = default_team(az, repo)?;
            let found = az.get(repo.org_api(&format!(
                "projects/{}/teams/{}/members?$top=500",
                encode(&repo.project),
                encode(&team.id)
            )))?;
            let mut people: Vec<Choice> = found["value"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| {
                    let who = &m["identity"];
                    if who["isContainer"] == true {
                        return None;
                    }
                    Some(Choice::new(
                        who["uniqueName"].as_str()?,
                        who["displayName"].as_str()?,
                    ))
                })
                .collect();
            people.sort_by_key(|c| c.label.to_lowercase());
            Ok(Some(ActionResult::options(
                std::iter::once(Choice::new("", "Unassigned"))
                    .chain(people)
                    .collect(),
            )))
        }
        "assignee.set" => {
            let id = id_param(&request.params)?;
            let who = request
                .form
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default();
            az.patch(
                repo.api(&format!("wit/workitems/{id}")),
                &json!([{ "op": "add", "path": "/fields/System.AssignedTo", "value": who }]),
            )?;
            Ok(Some(ActionResult::refresh()))
        }
        "field.save" => {
            let id = id_param(&request.params)?;
            let field = request
                .params
                .get("field")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let label = label_of(field)
                .ok_or_else(|| Error(format!("{field} isn't a field this page changes.")))?;
            let typed = match request.form.get("value") {
                Some(Value::Number(n)) => n.to_string(),
                Some(Value::String(s)) => s.trim().to_string(),
                _ => String::new(),
            };
            let op = if typed.is_empty() {
                // (Cleared: removed when it was set, else nothing to change)
                if request.params.get("set").and_then(Value::as_bool) != Some(true) {
                    return Ok(Some(ActionResult::refresh()));
                }
                json!({ "op": "remove", "path": format!("/fields/{field}") })
            } else {
                let value: f64 = typed
                    .parse()
                    .ok()
                    .filter(|v: &f64| v.is_finite() && *v >= 0.0)
                    .ok_or_else(|| Error(format!("{label} is a number of 0 or more.")))?;
                json!({ "op": "add", "path": format!("/fields/{field}"), "value": (value * 100.0).round() / 100.0 })
            };
            az.patch(repo.api(&format!("wit/workitems/{id}")), &json!([op]))?;
            Ok(Some(ActionResult::refresh()))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AzureDevOpsPlugin;
    use crate::testing::FakeHost;

    fn ask(action: &str, params: Value, form: Value) -> ActionRequest {
        ActionRequest {
            page: String::from("item"),
            action: action.to_string(),
            params: params.as_object().unwrap().clone(),
            form: form.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        }
    }

    fn patched(host: &FakeHost) -> Value {
        let sent = host.sent.borrow().last().cloned().unwrap();
        assert_eq!(sent.method, "PATCH");
        serde_json::from_str(sent.body.as_deref().unwrap()).unwrap()
    }

    /// The page shows the state and assignee to change in place, the estimates its type has (set or not), and the
    /// size its process has, each with a form to change it; a size its process lacks doesn't show.
    #[test]
    fn a_work_item_shows_its_assignee_estimates_and_story_points_to_edit() {
        let host = FakeHost::connected();
        host.answer("GET", "wit/workitems/42", 200, json!({ "id": 42, "fields": { "System.Title": "Fix the login", "System.WorkItemType": "User Story", "System.State": "Active", "System.AssignedTo": { "displayName": "Sam Lee" }, "Microsoft.VSTS.Scheduling.RemainingWork": 2.5, "Microsoft.VSTS.Scheduling.StoryPoints": 5.0 } }));
        host.answer("GET", "wit/workitemtypes/User%20Story/fields", 200, json!({ "value": [{ "referenceName": "Microsoft.VSTS.Scheduling.OriginalEstimate" }, { "referenceName": "Microsoft.VSTS.Scheduling.RemainingWork" }, { "referenceName": "Microsoft.VSTS.Scheduling.StoryPoints" }] }));
        let page = serde_json::to_value(
            AzureDevOpsPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("item"),
                        params: json!({ "id": "42" }).as_object().unwrap().clone(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        let items = page["children"][2]["items"].as_array().unwrap();
        let shown: Vec<(&str, String)> = items
            .iter()
            .map(|p| {
                (
                    p["label"].as_str().unwrap(),
                    p["value"]["text"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("Type", "User Story".into()),
                ("State", "Active".into()),
                ("Assigned To", "Sam Lee".into()),
                ("Original Estimate", "Not set".into()),
                ("Remaining Work", "2.5h".into()),
                ("Story Points", "5".into())
            ]
        );
        assert_eq!(items[2]["value"]["options"]["id"], "assignee.options");
        let remaining = &items[4]["edit"];
        assert_eq!(
            (
                remaining["fields"][0]["kind"].clone(),
                remaining["fields"][0]["value"].clone()
            ),
            (json!("number"), json!(2.5))
        );
        assert_eq!(
            remaining["submit"]["params"],
            json!({ "id": 42, "field": "Microsoft.VSTS.Scheduling.RemainingWork", "set": true })
        );
        assert!(page.to_string().contains("AB#42 Fix the login"));
    }

    /// The assignee is chosen from the team's people (groups left out), sorted, or none, and patched.
    #[test]
    fn the_assignee_is_chosen_from_the_teams_members() {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "_apis/projects/Shop",
            200,
            json!({ "defaultTeam": { "id": "team-1", "name": "Shop Team" } }),
        );
        host.answer("GET", "_apis/projects/Shop/teams/team-1/members", 200, json!({ "value": [
            { "identity": { "displayName": "Sam Lee", "uniqueName": "sam@acme.test" } },
            { "identity": { "displayName": "Builders", "uniqueName": "[Shop]\\Builders", "isContainer": true } },
            { "identity": { "displayName": "Kim Ray", "uniqueName": "kim@acme.test" } }
        ] }));
        host.answer("PATCH", "wit/workitems/42", 200, json!({ "id": 42 }));
        let offered = AzureDevOpsPlugin
            .action(
                &host,
                ask("assignee.options", json!({ "id": 42 }), json!({})),
            )
            .unwrap()
            .options
            .unwrap();
        assert_eq!(
            offered,
            [
                Choice::new("", "Unassigned"),
                Choice::new("kim@acme.test", "Kim Ray"),
                Choice::new("sam@acme.test", "Sam Lee")
            ]
        );
        assert!(
            AzureDevOpsPlugin
                .action(
                    &host,
                    ask(
                        "assignee.set",
                        json!({ "id": 42 }),
                        json!({ "value": "kim@acme.test" })
                    )
                )
                .unwrap()
                .refresh
        );
        assert_eq!(
            patched(&host),
            json!([{ "op": "add", "path": "/fields/System.AssignedTo", "value": "kim@acme.test" }])
        );
        AzureDevOpsPlugin
            .action(
                &host,
                ask("assignee.set", json!({ "id": 42 }), json!({ "value": "" })),
            )
            .unwrap();
        assert_eq!(patched(&host)[0]["value"], "", "unassigned");
    }

    /// An estimate or size typed is patched, rounded; cleared is removed only when it was set; anything else refused.
    #[test]
    fn estimates_and_story_points_are_saved_cleared_or_refused() {
        let host = FakeHost::connected();
        host.answer("PATCH", "wit/workitems/42", 200, json!({ "id": 42 }));
        let save = |field: &str, set: bool, value: &str| {
            AzureDevOpsPlugin.action(
                &host,
                ask(
                    "field.save",
                    json!({ "id": 42, "field": field, "set": set }),
                    json!({ "value": value }),
                ),
            )
        };
        assert!(
            save("Microsoft.VSTS.Scheduling.OriginalEstimate", false, "6.257")
                .unwrap()
                .refresh
        );
        assert_eq!(
            patched(&host),
            json!([{ "op": "add", "path": "/fields/Microsoft.VSTS.Scheduling.OriginalEstimate", "value": 6.26 }])
        );
        save("Microsoft.VSTS.Scheduling.Effort", true, "").unwrap();
        assert_eq!(
            patched(&host),
            json!([{ "op": "remove", "path": "/fields/Microsoft.VSTS.Scheduling.Effort" }])
        );
        let before = host.sent.borrow().len();
        assert!(
            save("Microsoft.VSTS.Scheduling.CompletedWork", false, " ")
                .unwrap()
                .refresh
        );
        assert_eq!(host.sent.borrow().len(), before, "nothing to clear");
        assert!(save("Microsoft.VSTS.Scheduling.RemainingWork", true, "-1").is_err());
        assert!(save("Microsoft.VSTS.Scheduling.RemainingWork", true, "soon").is_err());
        assert!(
            save("System.Title", true, "3").is_err(),
            "only estimates and sizes"
        );
        assert_eq!(host.sent.borrow().len(), before);
    }

    /// A work item's row or card opens it beside the page it's on.
    #[test]
    fn a_work_item_opens_beside_the_list() {
        let host = FakeHost::connected();
        let opened = AzureDevOpsPlugin
            .action(&host, ask("item.open", json!({ "id": 42 }), json!({})))
            .unwrap()
            .navigate
            .unwrap();
        assert_eq!(
            (opened.page.as_str(), opened.params.get("id"), opened.side),
            ("item", Some(&json!(42)), true)
        );
    }
}
