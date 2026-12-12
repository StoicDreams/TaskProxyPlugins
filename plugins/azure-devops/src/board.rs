//! The sprint board: the current iteration of the project's default team, its work items as cards in a column per
//! state category, a card moved to another column by changing its state to that category's state for its type, and a
//! switch to show only yours.
use crate::client::{AzureDevOps, Repo, encode};
use crate::open;
use std::collections::{HashMap, HashSet};
use taskproxy_plugin_sdk::ui::{self, Action, Choice, Node};
use taskproxy_plugin_sdk::*;

/// Where the board's Just Mine switch is kept, in the plugin's storage for the project.
pub const MINE_KEY: &str = "boardMine";

/// The state categories shown as columns, in order, by Azure DevOps' name and what the column says. Removed work items
/// are left off the board.
pub const COLUMNS: [(&str, &str); 4] = [
    ("Proposed", "Proposed"),
    ("InProgress", "In Progress"),
    ("Resolved", "Resolved"),
    ("Completed", "Completed"),
];

/// Shown even when no type on the board has a state in them.
const ALWAYS: [&str; 3] = ["Proposed", "InProgress", "Completed"];

/// The most work items read in one batch, as Azure DevOps allows.
const BATCH: usize = 200;

/// The most cards a board shows: a sprint with more is cut here, so its batches are a few requests at most.
pub const MOST_CARDS: usize = 1000;

/// A team of the project.
#[derive(Clone, Debug, PartialEq)]
pub struct Team {
    pub id: String,
    pub name: String,
}

/// The project's default team, whose sprints and members the board and the work item page use.
pub fn default_team(az: &AzureDevOps, repo: &Repo) -> Result<Team> {
    let project = az.get(repo.org_api(&format!("projects/{}", encode(&repo.project))))?;
    let team = &project["defaultTeam"];
    let id = team["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Error(format!("{} has no default team.", repo.project)))?;
    Ok(Team {
        id: id.to_string(),
        name: team["name"].as_str().unwrap_or(id).to_string(),
    })
}

/// A work item type's states, as name and category, in the order the process lists them.
pub fn states_of(az: &AzureDevOps, repo: &Repo, kind: &str) -> Result<Vec<(String, String)>> {
    let states = az.get(repo.api(&format!("wit/workitemtypes/{}/states", encode(kind))))?;
    Ok(states["value"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some((
                s["name"].as_str()?.to_string(),
                s["category"].as_str().unwrap_or_default().to_string(),
            ))
        })
        .collect())
}

/// What a column says for a category.
pub fn column_name(category: &str) -> &str {
    COLUMNS
        .iter()
        .find(|(c, _)| *c == category)
        .map(|(_, name)| *name)
        .unwrap_or(category)
}

/// A state's colour on a card, by its category.
pub fn category_theme(category: &str) -> &'static str {
    match category {
        "Proposed" => "secondary",
        "InProgress" => "info",
        "Resolved" => "warning",
        "Completed" => "success",
        _ => "",
    }
}

/// Hours as people say them: `3h`, `1.5h`.
pub fn hours_text(hours: f64) -> String {
    let hours = (hours * 100.0).round() / 100.0;
    if hours.fract() == 0.0 {
        format!("{}h", hours as i64)
    } else {
        format!("{hours}h")
    }
}

/// One work item on the board.
#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub id: u64,
    pub title: String,
    pub kind: String,
    pub state: String,
    pub assigned: String,
    pub remaining: Option<f64>,
}

/// The work items in a team's iteration, in its backlog's order, each once.
fn sprint_ids(az: &AzureDevOps, repo: &Repo, team: &Team, iteration: &str) -> Result<Vec<u64>> {
    let found = az.get(repo.team_api(
        &team.id,
        &format!(
            "work/teamsettings/iterations/{}/workitems",
            encode(iteration)
        ),
    ))?;
    let mut seen = HashSet::new();
    Ok(found["workItemRelations"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["target"]["id"].as_u64())
        .filter(|id| seen.insert(*id))
        .take(MOST_CARDS)
        .collect())
}

/// The cards for work items, read in batches; one deleted or hidden is left out, not failing the rest.
fn cards(az: &AzureDevOps, repo: &Repo, ids: &[u64]) -> Result<Vec<Card>> {
    let mut cards = Vec::new();
    for chunk in ids.chunks(BATCH) {
        let body = json!({
            "ids": chunk,
            "fields": ["System.Title", "System.State", "System.WorkItemType", "System.AssignedTo", "Microsoft.VSTS.Scheduling.RemainingWork"],
            "errorPolicy": "omit",
        });
        let found = az.post(repo.api("wit/workitemsbatch"), &body)?;
        cards.extend(
            found["value"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| {
                    let f = &w["fields"];
                    Some(Card {
                        id: w["id"].as_u64()?,
                        title: f["System.Title"].as_str().unwrap_or_default().to_string(),
                        kind: f["System.WorkItemType"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        state: f["System.State"].as_str().unwrap_or_default().to_string(),
                        assigned: f["System.AssignedTo"]["displayName"]
                            .as_str()
                            .or_else(|| f["System.AssignedTo"].as_str())
                            .unwrap_or_default()
                            .to_string(),
                        remaining: f["Microsoft.VSTS.Scheduling.RemainingWork"].as_f64(),
                    })
                }),
        );
    }
    Ok(cards)
}

/// Which of these work items are assigned to you, asked of Azure DevOps (`@Me`), which knows who the token is.
fn mine(az: &AzureDevOps, repo: &Repo, ids: &[u64]) -> Result<HashSet<u64>> {
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let list = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let query = format!(
        "SELECT [System.Id] FROM WorkItems WHERE [System.Id] IN ({list}) AND [System.AssignedTo] = @Me"
    );
    let found = az.post(repo.api("wit/wiql"), &json!({ "query": query }))?;
    Ok(found["workItems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| w["id"].as_u64())
        .collect())
}

fn card_node(repo: &Repo, card: &Card, category: &str) -> Node {
    let id = card.id;
    let mut children = vec![
        ui::row(vec![
            open(
                &repo.web(&format!("_workitems/edit/{id}")),
                &format!("AB#{id}"),
            ),
            ui::muted(card.kind.clone()),
        ]),
        ui::link(
            card.title.clone(),
            Action::new("item.open", format!("Open AB#{id}")).param("id", id),
        ),
        ui::muted(if card.assigned.is_empty() {
            String::from("Unassigned")
        } else {
            card.assigned.clone()
        }),
    ];
    if let Some(left) = card.remaining {
        children.push(ui::muted(format!("{} left", hours_text(left))));
    }
    // (Moved by choosing another column, whose choices are asked for only when it's clicked)
    children.push(Node::Select {
        text: card.state.clone(),
        theme: category_theme(category).to_string(),
        options: Action::new("board.columns", format!("Move AB#{id}"))
            .param("id", id)
            .param("kind", card.kind.clone())
            .param("category", category),
        action: Action::new("board.move", format!("Move AB#{id}"))
            .param("id", id)
            .param("kind", card.kind.clone()),
    });
    ui::stack(children)
}

/// The board page.
pub fn page(host: &dyn Host, az: &AzureDevOps, repo: &Repo) -> Result<Node> {
    let just_mine = host
        .store_get(MINE_KEY)?
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let toolbar = ui::toolbar(vec![
        ui::switch(
            Action::new("board.mine", "Just mine")
                .param("mine", !just_mine)
                .icon("user-check"),
            just_mine,
        ),
        ui::button(
            Action::new("board.refresh", "Refresh").icon("refresh"),
            "secondary",
        ),
    ]);
    let team = default_team(az, repo)?;
    let current =
        az.get(repo.team_api(&team.id, "work/teamsettings/iterations?$timeframe=current"))?;
    let Some(iteration) = current["value"].as_array().and_then(|v| v.first()) else {
        return Ok(ui::stack(vec![
            toolbar,
            ui::empty(format!(
                "{} has no current sprint. Set the team's iterations in Azure DevOps.",
                team.name
            )),
        ]));
    };
    let iteration_id = iteration["id"].as_str().unwrap_or_default();
    let ids = sprint_ids(az, repo, &team, iteration_id)?;
    let mut cards = cards(az, repo, &ids)?;
    if just_mine {
        let yours = mine(az, repo, &ids)?;
        cards.retain(|c| yours.contains(&c.id));
    }
    let mut states: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for kind in cards
        .iter()
        .map(|c| c.kind.clone())
        .collect::<std::collections::BTreeSet<_>>()
    {
        let found = states_of(az, repo, &kind).unwrap_or_default();
        states.insert(kind, found);
    }
    let category_of = |card: &Card| {
        states
            .get(&card.kind)
            .and_then(|s| s.iter().find(|(name, _)| *name == card.state))
            .map(|(_, c)| c.clone())
            .unwrap_or_else(|| String::from("Proposed"))
    };
    let shown: Vec<&str> = COLUMNS
        .iter()
        .map(|(c, _)| *c)
        .filter(|c| {
            ALWAYS.contains(c) || states.values().flatten().any(|(_, category)| category == c)
        })
        .collect();
    let columns = shown
        .iter()
        .map(|category| {
            let here: Vec<Node> = cards
                .iter()
                .filter(|card| category_of(card) == *category)
                .map(|card| card_node(repo, card, category))
                .collect();
            let mut children = vec![ui::heading(
                format!("{} ({})", column_name(category), here.len()),
                3,
            )];
            if here.is_empty() {
                children.push(ui::muted("Nothing here"));
            }
            children.extend(here);
            ui::stack(children)
        })
        .collect();
    let dates = |name: &str| {
        iteration["attributes"][name]
            .as_str()
            .map(|d| d.chars().take(10).collect::<String>())
    };
    let when = match (dates("startDate"), dates("finishDate")) {
        (Some(start), Some(end)) => format!("{start} to {end}, "),
        _ => String::new(),
    };
    Ok(ui::stack(vec![
        ui::heading(iteration["name"].as_str().unwrap_or("Current sprint"), 2),
        ui::muted(format!(
            "{when}{}{}",
            team.name,
            if just_mine { ", assigned to you" } else { "" }
        )),
        toolbar,
        ui::row(columns),
    ]))
}

/// The board's actions: Just Mine, Refresh, and a card's columns and move.
pub fn action(
    host: &dyn Host,
    az: &AzureDevOps,
    repo: &Repo,
    request: &ActionRequest,
) -> Result<Option<ActionResult>> {
    match request.action.as_str() {
        "board.mine" => {
            let on = request
                .params
                .get("mine")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            host.store_set(MINE_KEY, Some(json!(on)))?;
            Ok(Some(ActionResult::refresh()))
        }
        "board.refresh" => Ok(Some(ActionResult::refresh())),
        "board.columns" => {
            let kind = kind_param(request)?;
            let now = request
                .params
                .get("category")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let states = states_of(az, repo, kind)?;
            let choices = COLUMNS
                .iter()
                .filter(|(category, _)| {
                    *category != now && states.iter().any(|(_, c)| c == category)
                })
                .map(|(category, name)| Choice::new(*category, *name))
                .collect();
            Ok(Some(ActionResult::options(choices)))
        }
        "board.move" => {
            let id = request
                .params
                .get("id")
                .and_then(Value::as_u64)
                .ok_or_else(|| Error::new("Which work item?"))?;
            let kind = kind_param(request)?;
            let category = request
                .form
                .get("value")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| Error::new("Choose a column."))?;
            let states = states_of(az, repo, kind)?;
            let state = states
                .iter()
                .find(|(_, c)| c == category)
                .map(|(name, _)| name.clone())
                .ok_or_else(|| {
                    Error(format!(
                        "A {kind} has no state in {}.",
                        column_name(category)
                    ))
                })?;
            az.patch(
                repo.api(&format!("wit/workitems/{id}")),
                &json!([{ "op": "add", "path": "/fields/System.State", "value": state }]),
            )?;
            Ok(Some(ActionResult::refresh()))
        }
        _ => Ok(None),
    }
}

fn kind_param(request: &ActionRequest) -> Result<&str> {
    request
        .params
        .get("kind")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| Error::new("Which type of work item?"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AzureDevOpsPlugin;
    use crate::testing::FakeHost;

    /// A host with a team whose current sprint holds work items 1 (a story, active), 2 (a task, new) and 3 (a task,
    /// done), and 4 removed.
    fn sprint() -> FakeHost {
        let host = FakeHost::connected();
        host.answer(
            "GET",
            "_apis/projects/Shop",
            200,
            json!({ "defaultTeam": { "id": "team-1", "name": "Shop Team" } }),
        );
        host.answer("GET", "Shop/team-1/_apis/work/teamsettings/iterations", 200, json!({ "value": [{ "id": "it-9", "name": "Sprint 9", "attributes": { "startDate": "2026-12-01T00:00:00Z", "finishDate": "2026-12-14T00:00:00Z" } }] }));
        host.answer("GET", "Shop/team-1/_apis/work/teamsettings/iterations/it-9/workitems", 200, json!({ "workItemRelations": [
            { "rel": null, "source": null, "target": { "id": 1 } },
            { "rel": "System.LinkTypes.Hierarchy-Forward", "source": { "id": 1 }, "target": { "id": 2 } },
            { "rel": "System.LinkTypes.Hierarchy-Forward", "source": { "id": 1 }, "target": { "id": 3 } },
            { "rel": "System.LinkTypes.Hierarchy-Forward", "source": { "id": 1 }, "target": { "id": 4 } },
            { "rel": null, "source": null, "target": { "id": 2 } }
        ] }));
        host.answer("POST", "wit/workitemsbatch", 200, json!({ "value": [
            { "id": 1, "fields": { "System.Title": "Checkout <fast>", "System.State": "Active", "System.WorkItemType": "User Story", "System.AssignedTo": { "displayName": "Sam Lee", "uniqueName": "sam@acme.test" } } },
            { "id": 2, "fields": { "System.Title": "Cache prices", "System.State": "To Do", "System.WorkItemType": "Task", "Microsoft.VSTS.Scheduling.RemainingWork": 1.5 } },
            null,
            { "id": 3, "fields": { "System.Title": "Measure", "System.State": "Done", "System.WorkItemType": "Task", "System.AssignedTo": { "displayName": "Kim Ray" } } },
            { "id": 4, "fields": { "System.Title": "Dropped", "System.State": "Removed", "System.WorkItemType": "Task" } }
        ] }));
        host.answer("GET", "wit/workitemtypes/User%20Story/states", 200, json!({ "value": [{ "name": "New", "category": "Proposed" }, { "name": "Active", "category": "InProgress" }, { "name": "Resolved", "category": "Resolved" }, { "name": "Closed", "category": "Completed" }] }));
        host.answer("GET", "wit/workitemtypes/Task/states", 200, json!({ "value": [{ "name": "To Do", "category": "Proposed" }, { "name": "Doing", "category": "InProgress" }, { "name": "Done", "category": "Completed" }, { "name": "Removed", "category": "Removed" }] }));
        host
    }

    fn render(host: &FakeHost) -> Value {
        serde_json::to_value(
            AzureDevOpsPlugin
                .render(
                    host,
                    RenderRequest {
                        page: String::from("board"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap()
    }

    /// The columns' headings and the ids of the cards under each, from the board's row of columns.
    fn columns(page: &Value) -> Vec<(String, Vec<String>)> {
        let row = page["children"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["type"] == "row")
            .unwrap();
        row["children"]
            .as_array()
            .unwrap()
            .iter()
            .map(|column| {
                let children = column["children"].as_array().unwrap();
                let cards = children
                    .iter()
                    .filter(|n| n["type"] == "stack")
                    .map(|card| {
                        card["children"][0]["children"][0]["text"]
                            .as_str()
                            .unwrap()
                            .to_string()
                    })
                    .collect();
                (children[0]["text"].as_str().unwrap().to_string(), cards)
            })
            .collect()
    }

    /// The current sprint's work items are cards in a column per state category, each once, removed ones left off,
    /// with the sprint's name and dates, and each card's assignee and remaining work.
    #[test]
    fn the_sprint_board_shows_cards_in_a_column_per_state_category() {
        let host = sprint();
        let page = render(&host);
        let text = page.to_string();
        assert_eq!(
            columns(&page),
            [
                (String::from("Proposed (1)"), vec![String::from("AB#2")]),
                (String::from("In Progress (1)"), vec![String::from("AB#1")]),
                (String::from("Resolved (0)"), vec![]),
                (String::from("Completed (1)"), vec![String::from("AB#3")]),
            ]
        );
        assert!(
            text.contains("Sprint 9") && text.contains("2026-12-01 to 2026-12-14, Shop Team"),
            "{text}"
        );
        assert!(
            text.contains("Sam Lee")
                && text.contains("Unassigned")
                && text.contains("1.5h left")
                && text.contains("Checkout <fast>"),
            "{text}"
        );
        let batch: Value = serde_json::from_str(
            host.sent
                .borrow()
                .iter()
                .find(|r| r.url.contains("workitemsbatch"))
                .unwrap()
                .body
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            (batch["ids"].clone(), batch["errorPolicy"].clone()),
            (json!([1, 2, 3, 4]), json!("omit"))
        );
    }

    /// A sprint with more work items than a board shows is read only so far.
    #[test]
    fn a_huge_sprint_is_read_only_so_far() {
        let host = sprint();
        let relations: Vec<Value> = (1..=(MOST_CARDS as u64 + 500))
            .map(|id| json!({ "target": { "id": id } }))
            .collect();
        host.answer(
            "GET",
            "Shop/team-1/_apis/work/teamsettings/iterations/it-9/workitems",
            200,
            json!({ "workItemRelations": relations }),
        );
        render(&host);
        let asked: usize = host
            .sent
            .borrow()
            .iter()
            .filter(|r| r.url.contains("workitemsbatch"))
            .map(|r| {
                serde_json::from_str::<Value>(r.body.as_deref().unwrap()).unwrap()["ids"]
                    .as_array()
                    .unwrap()
                    .len()
            })
            .sum();
        assert_eq!(asked, MOST_CARDS);
    }

    /// Just Mine is kept for the project and shows only the cards Azure DevOps says are assigned to you.
    #[test]
    fn just_mine_shows_only_your_cards_and_is_kept() {
        let host = sprint();
        host.answer(
            "POST",
            "wit/wiql",
            200,
            json!({ "workItems": [{ "id": 3 }] }),
        );
        let ask = ActionRequest {
            page: String::from("board"),
            action: String::from("board.mine"),
            params: json!({ "mine": true }).as_object().unwrap().clone(),
            ..Default::default()
        };
        assert!(AzureDevOpsPlugin.action(&host, ask).unwrap().refresh);
        assert_eq!(host.store.borrow().get(MINE_KEY), Some(&json!(true)));
        let page = render(&host);
        let cards: Vec<String> = columns(&page)
            .into_iter()
            .flat_map(|(_, cards)| cards)
            .collect();
        assert_eq!(cards, ["AB#3"]);
        let wiql: Value = serde_json::from_str(
            host.sent
                .borrow()
                .iter()
                .find(|r| r.url.contains("wit/wiql"))
                .unwrap()
                .body
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            wiql["query"],
            "SELECT [System.Id] FROM WorkItems WHERE [System.Id] IN (1,2,3,4) AND [System.AssignedTo] = @Me"
        );
        assert!(page.to_string().contains("assigned to you"));
    }

    /// A card moves to another column of its type's: offered the others, and set to the type's state in the one chosen.
    #[test]
    fn a_card_moves_to_another_column_by_changing_its_state() {
        let host = sprint();
        host.answer("PATCH", "wit/workitems/2", 200, json!({ "id": 2 }));
        let ask = |action: &str, params: Value, form: Value| ActionRequest {
            page: String::from("board"),
            action: action.to_string(),
            params: params.as_object().unwrap().clone(),
            form: form.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        };
        let offered = AzureDevOpsPlugin
            .action(
                &host,
                ask(
                    "board.columns",
                    json!({ "id": 2, "kind": "Task", "category": "Proposed" }),
                    json!({}),
                ),
            )
            .unwrap();
        assert_eq!(
            offered.options.unwrap(),
            [
                Choice::new("InProgress", "In Progress"),
                Choice::new("Completed", "Completed")
            ]
        );
        let moved = AzureDevOpsPlugin
            .action(
                &host,
                ask(
                    "board.move",
                    json!({ "id": 2, "kind": "Task" }),
                    json!({ "value": "InProgress" }),
                ),
            )
            .unwrap();
        assert!(moved.refresh);
        let sent = host.sent.borrow().last().cloned().unwrap();
        assert_eq!(sent.method, "PATCH");
        assert_eq!(
            serde_json::from_str::<Value>(sent.body.as_deref().unwrap()).unwrap(),
            json!([{ "op": "add", "path": "/fields/System.State", "value": "Doing" }])
        );
        assert!(
            AzureDevOpsPlugin
                .action(
                    &host,
                    ask(
                        "board.move",
                        json!({ "id": 2, "kind": "Task" }),
                        json!({ "value": "Resolved" })
                    )
                )
                .is_err(),
            "a Task has no Resolved state"
        );
    }

    /// A team with no current sprint says so, keeping the switch to show only yours.
    #[test]
    fn a_team_with_no_current_sprint_says_so() {
        let host = sprint();
        host.answer(
            "GET",
            "Shop/team-1/_apis/work/teamsettings/iterations",
            200,
            json!({ "value": [] }),
        );
        let text = render(&host).to_string();
        assert!(
            text.contains("Shop Team has no current sprint") && text.contains("Just mine"),
            "{text}"
        );
    }

    #[test]
    fn hours_read_as_people_say_them() {
        assert_eq!(
            (
                hours_text(3.0).as_str(),
                hours_text(1.5).as_str(),
                hours_text(0.333).as_str()
            ),
            ("3h", "1.5h", "0.33h")
        );
    }
}
