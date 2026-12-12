//! TeamDynamix for Task Proxy: the open tickets assigned to you in one ticketing application (`tickets`), each opened
//! beside the list (`ticket`) with its feed, a comment box, its status changed in place, and the header's timer started
//! on it. For Task Proxy's commits, tickets are named `TDX#12345` (TeamDynamix doesn't link commits itself), and a
//! pushed commit is noted in the ticket's feed, moving it to the status chosen. Time logged from the header's timer is
//! a feed comment, since TeamDynamix's time entries need a time type and project the plugin can't know.
//!
//! The organization's server is a server variable (spec 0.1.7), required here even though server variables are
//! optional in general: TeamDynamix has no one host every organization shares. The sign-in is a user name and password,
//! or a BEID and its web services key (two settings either way, since Task Proxy needs every setting but the server
//! before a project is set up for the plugin).
mod client;
mod ticket;

use client::Tdx;
use taskproxy_plugin_sdk::ui::{self, Action, Column, Node, TableRow};
use taskproxy_plugin_sdk::*;

pub struct TeamDynamixPlugin;

/// The most tickets listed.
pub const MOST: usize = 50;

/// The status classes of open tickets: New (1), In Process (2) and On Hold (5); Completed is 3 and Cancelled 4.
pub const OPEN_STATUS_CLASSES: [u64; 3] = [1, 2, 5];

fn settings_button() -> Node {
    ui::button(
        Action::host("Open TeamDynamix settings", HostAction::OpenSettings).icon("gear"),
        "primary",
    )
}

/// Shown on every page until the server, the application and the sign-in are set.
fn setup() -> Node {
    ui::stack(vec![
        ui::notice(
            "TeamDynamix needs your organization's server, the ticketing application, and a sign-in before it can connect.",
            "info",
        ),
        ui::markdown(
            "1. **Server** (required): your organization's TeamDynamix, such as `yourorg.teamdynamix.com`, or `https://yourorg.teamdynamix.com/SBTDWebApi` for its sandbox.\n2. **Ticketing application id**: the number after `/Apps/` in a ticket's address in TeamDynamix.\n3. **User name or BEID** and **Password or web services key**: your own user name and password, or your organization's BEID and web services key (TDAdmin, Organization Details), which sign in as a service account, so My Tickets lists everyone's.\n\nThe password or key is saved encrypted with your other Task Proxy secrets, only this plugin can read it, and it is only ever sent to the server you name.",
        ),
        ui::toolbar(vec![settings_button()]),
    ])
}

/// How a commit message names a ticket: `TDX#12345`.
pub fn reference(id: u64) -> String {
    format!("TDX#{id}")
}

/// A ticket's id from a key or search: `12345`, `#12345` or `TDX#12345`.
pub fn ticket_id(text: &str) -> Option<u64> {
    let text = text.trim();
    // (`get`, not a slice: a search's fourth byte may be inside a longer character)
    let text = match text.get(..4) {
        Some(start) if start.eq_ignore_ascii_case("TDX#") => &text[4..],
        _ => text.trim_start_matches('#'),
    };
    text.parse().ok()
}

fn id_of(key: &str) -> Result<u64> {
    ticket_id(key).ok_or_else(|| Error(format!("{key} isn't a TeamDynamix ticket's id.")))
}

/// HTML from TeamDynamix as plain text: line breaks kept, tags left out, entities read.
pub fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let tag = rest[start + 1..start + end]
            .trim_start_matches('/')
            .to_ascii_lowercase();
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or_default();
        if matches!(name, "br" | "p" | "div" | "li" | "tr")
            && !out.ends_with('\n')
            && !out.is_empty()
        {
            out.push('\n');
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    let out = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    out.trim().to_string()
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

/// A button opening a ticket on TeamDynamix.
pub fn open_button(url: &str) -> Node {
    ui::button(
        Action::host(
            "Open in TeamDynamix",
            HostAction::OpenUrl {
                url: url.to_string(),
            },
        )
        .icon("arrow-corner-from-square"),
        "",
    )
}

fn open_link(url: &str, label: &str) -> Node {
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

/// Open tickets, newest first: assigned to `uid` when given, else everyone's, holding `search` (a typed id finds that
/// ticket).
fn search(tdx: &Tdx, search: &str, uid: Option<&str>) -> Result<Vec<Value>> {
    // A number typed finds that ticket; one that isn't a ticket's (or can't be seen) is searched for as text, rather
    // than failing the search
    if let Some(id) = ticket_id(search)
        && let Ok(ticket) = tdx.get(tdx.app(&format!("tickets/{id}")))
    {
        return Ok(vec![ticket]);
    }
    let mut body = json!({ "MaxResults": MOST, "StatusClassIDs": OPEN_STATUS_CLASSES });
    if !search.trim().is_empty() {
        body["SearchText"] = json!(search.trim());
    }
    if let Some(uid) = uid {
        body["ResponsibilityUids"] = json!([uid]);
    }
    let mut found = tdx
        .post(tdx.app("tickets/search"), &body)?
        .as_array()
        .cloned()
        .unwrap_or_default();
    found.sort_by(|a, b| b["ModifiedDate"].as_str().cmp(&a["ModifiedDate"].as_str()));
    found.truncate(MOST);
    Ok(found)
}

/// Whether a param is on: `true`, or the text an address gives.
fn on(params: &Map<String, Value>, name: &str) -> bool {
    params.get(name).is_some_and(|v| v == true || v == "true")
}

/// My Tickets: yours, or everyone's open ones, each opened beside the list.
fn tickets_page(tdx: &Tdx, params: &Map<String, Value>) -> Result<Node> {
    let everyone = on(params, "everyone");
    let uid = if everyone { None } else { tdx.me()? };
    let said = match (&uid, everyone) {
        (Some(_), _) => "Open tickets you're responsible for",
        (None, true) => "Everyone's open tickets",
        (None, false) => {
            "Everyone's open tickets: a web services key signs in as a service account, not as you"
        }
    };
    let tools = ui::toolbar(vec![
        ui::switch(
            Action::new("everyone", "Everyone's tickets").param("on", !everyone),
            everyone,
        ),
        ui::button(Action::new("refresh", "Refresh").icon("refresh"), ""),
    ]);
    let found = search(tdx, "", uid.as_deref())?;
    if found.is_empty() {
        return Ok(ui::stack(vec![tools, ui::empty("No open tickets here.")]));
    }
    let rows = found
        .iter()
        .filter_map(|t| {
            let id = t["ID"].as_u64()?;
            let field = |name: &str| t[name].as_str().unwrap_or_default().to_string();
            Some(TableRow {
                cells: vec![
                    open_link(&tdx.ticket_url(id), &reference(id)),
                    ui::text(field("Title")),
                    ui::badge(field("StatusName"), "info"),
                    ui::muted(field("PriorityName")),
                    ui::muted(field("RequestorName")),
                ],
                action: Some(
                    Action::new("open", format!("Open {}", reference(id))).param("id", id),
                ),
                theme: String::new(),
            })
        })
        .collect();
    Ok(ui::stack(vec![
        tools,
        ui::muted(said),
        Node::Table {
            columns: ["Ticket", "Title", "Status", "Priority", "Requestor"]
                .into_iter()
                .map(Column::from)
                .collect(),
            rows,
            angled: false,
        },
    ]))
}

/// The feed comment noting a pushed commit: its short id, branch and message, and its address when known.
pub fn commit_comment(request: &TicketCommitRequest) -> String {
    let short: String = request.commit.chars().take(7).collect();
    let branch = if request.branch.is_empty() {
        String::new()
    } else {
        format!(" on {}", request.branch)
    };
    let mut text = format!("Commit {short}{branch}: {}", request.message.trim());
    if let Some(url) = request.url.as_deref().filter(|u| !u.is_empty()) {
        text.push_str(&format!("\n{url}"));
    }
    text
}

fn connected(host: &dyn Host) -> Result<Tdx<'_>> {
    Tdx::connect(host)?.ok_or_else(|| Error::new("Enter the TeamDynamix server, application id and sign-in in the plugin's settings first."))
}

impl Plugin for TeamDynamixPlugin {
    fn render(&self, host: &dyn Host, request: RenderRequest) -> Result<Node> {
        let tdx = match Tdx::connect(host) {
            Ok(Some(tdx)) => tdx,
            Ok(None) => return Ok(setup()),
            Err(err) => {
                return Ok(ui::stack(vec![
                    ui::notice(err.0, "warning"),
                    ui::toolbar(vec![settings_button()]),
                ]));
            }
        };
        let page = match request.page.as_str() {
            "tickets" => tickets_page(&tdx, &request.params),
            "ticket" => ticket::page(host, &tdx, &request.params),
            other => return Err(Error(format!("TeamDynamix has no page named {other}."))),
        };
        page.or_else(|err| {
            if err.0.contains("settings") || err.0.contains("application id") {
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
        let tdx = connected(host)?;
        match request.action.as_str() {
            "refresh" => return Ok(ActionResult::refresh()),
            "open" => {
                return Ok(ActionResult::navigate(
                    "ticket",
                    json!({ "id": ticket::id_param(&request.params)? })
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                )
                .beside());
            }
            "everyone" => {
                return Ok(ActionResult::navigate(
                    "tickets",
                    json!({ "everyone": on(&request.params, "on") })
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                ));
            }
            _ => {}
        }
        if let Some(result) = ticket::action(&tdx, &request)? {
            return Ok(result);
        }
        Err(Error(format!(
            "TeamDynamix does not know the action {}.",
            request.action
        )))
    }

    fn tickets(&self, host: &dyn Host, request: TicketsRequest) -> Result<Vec<Ticket>> {
        let Some(tdx) = Tdx::connect(host)? else {
            return Ok(Vec::new());
        };
        let uid = if request.everyone { None } else { tdx.me()? };
        Ok(search(&tdx, &request.search, uid.as_deref())?
            .iter()
            .filter_map(|t| {
                let id = t["ID"].as_u64()?;
                Some(Ticket {
                    key: id.to_string(),
                    title: t["Title"].as_str().unwrap_or_default().to_string(),
                    url: tdx.ticket_url(id),
                    reference: reference(id),
                })
            })
            .collect())
    }

    /// The commit in the ticket's feed, moving it to the status chosen in the same entry.
    fn ticket_commit(&self, host: &dyn Host, request: TicketCommitRequest) -> Result<()> {
        let tdx = connected(host)?;
        let id = id_of(&request.key)?;
        let status =
            match request
                .move_to
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(status) => Some(status.parse::<u64>().map_err(|_| {
                    Error(format!("{status} isn't one of TeamDynamix's statuses."))
                })?),
                None => None,
            };
        ticket::note(&tdx, id, &commit_comment(&request), status)
    }

    /// The application's other active statuses, by id.
    fn ticket_moves(
        &self,
        host: &dyn Host,
        request: TicketMovesRequest,
    ) -> Result<Vec<TicketMove>> {
        let Some(tdx) = Tdx::connect(host)? else {
            return Ok(Vec::new());
        };
        let id = id_of(&request.key)?;
        let now = tdx.get(tdx.app(&format!("tickets/{id}")))?["StatusID"].as_u64();
        Ok(ticket::statuses(&tdx)?
            .into_iter()
            .filter(|(status, _)| Some(*status) != now)
            .map(|(status, name)| TicketMove {
                id: status.to_string(),
                name,
            })
            .collect())
    }

    /// Time spent, as a comment in the ticket's feed (`lowerRemaining` changes nothing: no estimate is kept here).
    fn ticket_time(&self, host: &dyn Host, request: TicketTimeRequest) -> Result<()> {
        let tdx = connected(host)?;
        let id = id_of(&request.key)?;
        let comment = request.comment.trim();
        let text = if comment.is_empty() {
            format!("Spent {}.", time_text(request.seconds))
        } else {
            format!("Spent {}: {comment}", time_text(request.seconds))
        };
        ticket::note(&tdx, id, &text, None)
    }

    /// A comment from one of Task Proxy's agents, as the user let it, added as plain text.
    fn ticket_comment(&self, host: &dyn Host, request: TicketCommentRequest) -> Result<()> {
        let tdx = connected(host)?;
        let id = id_of(&request.key)?;
        let text = request.text.trim();
        if text.is_empty() {
            return Err(Error::new("The comment is empty."));
        }
        ticket::note(&tdx, id, text, None)
    }
}

export_plugin!(TeamDynamixPlugin);

/// A stand-in for Task Proxy, for tests, which never run as WebAssembly.
#[cfg(not(target_arch = "wasm32"))]
pub mod testing {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    /// Answers HTTP requests from canned responses by method and the address's path after
    /// `https://tdx.example.edu/TDWebApi/api/` without its query, and keeps what was sent.
    pub struct FakeHost {
        pub vars: HashMap<String, String>,
        pub answers: RefCell<HashMap<String, (u16, String)>>,
        /// Statuses to answer the next requests other than sign-ins with, before their own answers.
        pub statuses: RefCell<Vec<u16>>,
        pub sent: RefCell<Vec<HttpRequest>>,
        pub store: RefCell<HashMap<String, Value>>,
        pub now: RefCell<u64>,
        /// The spec Task Proxy runs the plugin with; `None` for a host that can't say.
        pub spec: RefCell<Option<String>>,
    }

    impl FakeHost {
        pub const BEID: &str = "0f8e2a3b-1c2d-4e5f-8a9b-0c1d2e3f4a5b";

        /// Set up for tdx.example.edu's application 42, signing in as `sam`.
        pub fn connected() -> Self {
            let vars = [
                (client::SERVER_SETTING, "tdx.example.edu"),
                (client::APP_SETTING, "42"),
                (client::USER_SETTING, "sam"),
                (client::SECRET_SETTING, "hunter2"),
            ];
            FakeHost {
                vars: vars
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                answers: RefCell::default(),
                statuses: RefCell::default(),
                sent: RefCell::default(),
                store: RefCell::default(),
                now: RefCell::new(1_000_000),
                spec: RefCell::default(),
            }
        }

        /// Signing in with the organization's BEID and web services key.
        pub fn admin() -> Self {
            let mut host = FakeHost::connected();
            host.vars
                .insert(client::USER_SETTING.to_string(), Self::BEID.to_string());
            host.vars
                .insert(client::SECRET_SETTING.to_string(), String::from("key-1"));
            host
        }

        /// Connected, with sign-ins and `auth/getuser` (UID `u-1`) answered.
        pub fn signed_in() -> Self {
            let host = FakeHost::connected();
            host.text("POST", "auth", 200, "token-1");
            host.answer(
                "GET",
                "auth/getuser",
                200,
                json!({ "UID": "u-1", "FullName": "Sam Diaz" }),
            );
            host
        }

        pub fn answer(&self, method: &str, path: &str, status: u16, body: Value) {
            self.text(method, path, status, &body.to_string());
        }

        /// An answer that is text, as a sign-in's token.
        pub fn text(&self, method: &str, path: &str, status: u16, body: &str) {
            self.answers
                .borrow_mut()
                .insert(format!("{method} {path}"), (status, body.to_string()));
        }

        /// The JSON body of the last request sent.
        pub fn last_body(&self) -> Value {
            serde_json::from_str(
                self.sent
                    .borrow()
                    .last()
                    .and_then(|r| r.body.as_deref())
                    .unwrap_or("null"),
            )
            .unwrap()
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
            Ok(None)
        }
        fn now_ms(&self) -> Result<u64> {
            Ok(*self.now.borrow())
        }
        fn host_info(&self) -> Result<HostInfo> {
            let spec = self
                .spec
                .borrow()
                .clone()
                .ok_or_else(|| Error::new("Task Proxy did not understand the request."))?;
            Ok(HostInfo {
                app: String::from("2.0.0"),
                spec,
                platform: String::from("linux"),
            })
        }
        fn http(&self, request: &HttpRequest) -> Result<HttpResponse> {
            self.sent.borrow_mut().push(request.clone());
            let path = request
                .url
                .strip_prefix("https://tdx.example.edu/TDWebApi/api/")
                .unwrap_or(&request.url);
            let path = path.split('?').next().unwrap_or(path);
            if !path.starts_with("auth") || path == "auth/getuser" {
                let mut statuses = self.statuses.borrow_mut();
                if !statuses.is_empty() {
                    return Ok(HttpResponse {
                        status: statuses.remove(0),
                        body: String::new(),
                    });
                }
            }
            let key = format!("{} {}", request.method, path);
            let (status, body) = self
                .answers
                .borrow()
                .get(&key)
                .cloned()
                .ok_or_else(|| Error(format!("No answer set for {key}")))?;
            Ok(HttpResponse { status, body })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::FakeHost;
    use super::*;

    fn list_answer(host: &FakeHost) {
        host.answer(
            "POST",
            "42/tickets/search",
            200,
            json!([
                { "ID": 7, "Title": "Printer offline", "StatusName": "In Process", "PriorityName": "High", "RequestorName": "Lee Park", "ModifiedDate": "2026-12-01T10:00:00Z" },
                { "ID": 9, "Title": "New laptop", "StatusName": "New", "PriorityName": "Low", "RequestorName": "Kim Ng", "ModifiedDate": "2026-12-03T10:00:00Z" }
            ]),
        );
    }

    #[test]
    fn tickets_are_named_by_id_with_or_without_tdx() {
        assert_eq!(ticket_id("12345"), Some(12345));
        assert_eq!(ticket_id(" TDX#12345 "), Some(12345));
        assert_eq!(ticket_id("tdx#7"), Some(7));
        assert_eq!(ticket_id("#7"), Some(7));
        assert_eq!(ticket_id("printer"), None);
        // Text whose fourth byte is inside a longer character is no id, and no crash.
        assert_eq!(ticket_id("ab\u{20ac}"), None);
        assert_eq!(ticket_id("\u{65e5}\u{672c}\u{8a9e}"), None);
        assert_eq!(reference(12345), "TDX#12345");
        assert_eq!(
            plain("<p>One &amp; two</p><p>Three<br/>four &lt;x&gt;</p>"),
            "One & two\nThree\nfour <x>"
        );
        assert_eq!(time_text(5400), "1h 30m");
        assert_eq!(time_text(2700), "45m");
    }

    /// Every page asks for the settings until the server, application and sign-in are set; a bad one is said.
    #[test]
    fn pages_show_the_setup_until_everything_is_set() {
        let mut host = FakeHost::connected();
        host.vars.remove(client::SERVER_SETTING);
        let page = serde_json::to_string(
            &TeamDynamixPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("tickets"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(
            page.contains("needs your organization's server") && page.contains("openSettings"),
            "{page}"
        );
        assert!(host.sent.borrow().is_empty());
        assert!(
            TeamDynamixPlugin
                .tickets(&host, TicketsRequest::default())
                .unwrap()
                .is_empty()
        );
        host.vars.insert(
            client::SERVER_SETTING.to_string(),
            String::from("http://tdx.example.edu"),
        );
        let page = serde_json::to_string(
            &TeamDynamixPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("tickets"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(
            page.contains("needs an https address") && page.contains("openSettings"),
            "{page}"
        );
        let refused = FakeHost::connected();
        refused.text("POST", "auth", 401, "");
        let page = serde_json::to_string(
            &TeamDynamixPlugin
                .render(
                    &refused,
                    RenderRequest {
                        page: String::from("tickets"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(
            page.contains("did not accept the user name and password")
                && page.contains("openSettings"),
            "{page}"
        );
    }

    /// My Tickets lists your open tickets, newest first, each opening beside the list; Everyone's widens it.
    #[test]
    fn my_tickets_lists_yours_and_opens_them_beside_the_list() {
        let host = FakeHost::signed_in();
        list_answer(&host);
        let page = serde_json::to_value(
            TeamDynamixPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("tickets"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            host.last_body(),
            json!({ "MaxResults": 50, "StatusClassIDs": [1, 2, 5], "ResponsibilityUids": ["u-1"] })
        );
        let rows = &page["children"][2]["rows"];
        assert_eq!(
            rows[0]["action"],
            json!({ "id": "open", "label": "Open TDX#9", "params": { "id": 9 } })
        );
        assert_eq!(rows[1]["cells"][1]["text"], "Printer offline");
        let open = TeamDynamixPlugin
            .action(
                &host,
                ActionRequest {
                    page: String::from("tickets"),
                    action: String::from("open"),
                    params: json!({ "id": 9 }).as_object().cloned().unwrap(),
                    ..Default::default()
                },
            )
            .unwrap();
        let navigate = open.navigate.unwrap();
        assert_eq!(
            (
                navigate.page.as_str(),
                navigate.side,
                navigate.params["id"].as_u64()
            ),
            ("ticket", true, Some(9))
        );
        let widen = TeamDynamixPlugin
            .action(
                &host,
                ActionRequest {
                    page: String::from("tickets"),
                    action: String::from("everyone"),
                    params: json!({ "on": true }).as_object().cloned().unwrap(),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(widen.navigate.unwrap().params["everyone"], true);
        TeamDynamixPlugin
            .render(
                &host,
                RenderRequest {
                    page: String::from("tickets"),
                    params: json!({ "everyone": "true" }).as_object().cloned().unwrap(),
                },
            )
            .unwrap();
        assert!(
            host.last_body().get("ResponsibilityUids").is_none(),
            "{}",
            host.last_body()
        );
    }

    /// A web services key signs in as a service account, so My Tickets says it lists everyone's.
    #[test]
    fn a_web_services_key_lists_everyones_tickets() {
        let host = FakeHost::admin();
        host.text("POST", "auth/loginadmin", 200, "admin-token");
        list_answer(&host);
        let page = serde_json::to_string(
            &TeamDynamixPlugin
                .render(
                    &host,
                    RenderRequest {
                        page: String::from("tickets"),
                        params: Default::default(),
                    },
                )
                .unwrap(),
        )
        .unwrap();
        assert!(page.contains("service account"), "{page}");
        assert!(host.last_body().get("ResponsibilityUids").is_none());
        assert!(!host.sent.borrow().iter().any(|r| r.url.contains("getuser")));
    }

    /// The picker's tickets: yours by text, a typed id found directly, and everyone's when asked.
    #[test]
    fn tickets_are_found_by_text_by_id_or_for_everyone() {
        let host = FakeHost::signed_in();
        list_answer(&host);
        let found = TeamDynamixPlugin
            .tickets(
                &host,
                TicketsRequest {
                    search: String::from("printer"),
                    everyone: false,
                },
            )
            .unwrap();
        assert_eq!(
            host.last_body(),
            json!({ "MaxResults": 50, "StatusClassIDs": [1, 2, 5], "SearchText": "printer", "ResponsibilityUids": ["u-1"] })
        );
        assert_eq!(
            (
                found[1].key.as_str(),
                found[1].reference.as_str(),
                found[1].url.as_str()
            ),
            (
                "7",
                "TDX#7",
                "https://tdx.example.edu/TDNext/Apps/42/Tickets/TicketDet?TicketID=7"
            )
        );
        TeamDynamixPlugin
            .tickets(
                &host,
                TicketsRequest {
                    search: String::new(),
                    everyone: true,
                },
            )
            .unwrap();
        assert_eq!(
            host.last_body(),
            json!({ "MaxResults": 50, "StatusClassIDs": [1, 2, 5] })
        );
        host.answer(
            "GET",
            "42/tickets/12345",
            200,
            json!({ "ID": 12345, "Title": "VPN" }),
        );
        let found = TeamDynamixPlugin
            .tickets(
                &host,
                TicketsRequest {
                    search: String::from("TDX#12345"),
                    everyone: false,
                },
            )
            .unwrap();
        assert_eq!(
            found.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["VPN"]
        );
    }

    /// A number typed that isn't a ticket's id is searched for as text, not answered with an error.
    #[test]
    fn a_number_that_is_no_tickets_id_is_searched_for_as_text() {
        let host = FakeHost::signed_in();
        host.answer("GET", "42/tickets/2026", 404, json!({}));
        list_answer(&host);
        let found = TeamDynamixPlugin
            .tickets(
                &host,
                TicketsRequest {
                    search: String::from("2026"),
                    everyone: true,
                },
            )
            .unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(host.last_body()["SearchText"], "2026");
    }

    /// A pushed commit is noted in the feed as plain text, moving the ticket to the status chosen; the moves offered
    /// are the application's other active statuses.
    #[test]
    fn a_pushed_commit_is_noted_and_moves_the_ticket() {
        let host = FakeHost::signed_in();
        host.answer(
            "GET",
            "42/tickets/7",
            200,
            json!({ "ID": 7, "StatusID": 2 }),
        );
        host.answer("GET", "42/tickets/statuses", 200, json!([{ "ID": 1, "Name": "New", "IsActive": true }, { "ID": 2, "Name": "In Process", "IsActive": true }, { "ID": 3, "Name": "Resolved", "IsActive": true }, { "ID": 8, "Name": "Retired", "IsActive": false }]));
        host.answer("POST", "42/tickets/7/feed", 200, json!({ "ID": 1 }));
        let moves = TeamDynamixPlugin
            .ticket_moves(
                &host,
                TicketMovesRequest {
                    key: String::from("TDX#7"),
                },
            )
            .unwrap();
        assert_eq!(
            moves
                .iter()
                .map(|m| (m.id.as_str(), m.name.as_str()))
                .collect::<Vec<_>>(),
            [("1", "New"), ("3", "Resolved")]
        );
        let request = TicketCommitRequest {
            key: String::from("7"),
            branch: String::from("main"),
            commit: String::from("0123456789"),
            message: String::from("TDX#7 Restart the <spooler>\n"),
            url: Some(String::from(
                "https://git.example.edu/it/print/commit/0123456789",
            )),
            move_to: Some(String::from("3")),
            ..Default::default()
        };
        TeamDynamixPlugin.ticket_commit(&host, request).unwrap();
        assert_eq!(
            host.last_body(),
            json!({ "Comments": "Commit 0123456 on main: TDX#7 Restart the <spooler>\nhttps://git.example.edu/it/print/commit/0123456789", "IsPrivate": false, "IsRichHtml": false, "NewStatusID": 3 })
        );
        TeamDynamixPlugin
            .ticket_commit(
                &host,
                TicketCommitRequest {
                    key: String::from("7"),
                    commit: String::from("abc"),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(
            host.last_body().get("NewStatusID").is_none(),
            "left where it is"
        );
        assert!(
            TeamDynamixPlugin
                .ticket_commit(
                    &host,
                    TicketCommitRequest {
                        key: String::from("7"),
                        commit: String::from("abc"),
                        move_to: Some(String::from("Resolved")),
                        ..Default::default()
                    }
                )
                .is_err()
        );
    }

    /// Time from the header's timer is a feed comment; an agent's comment is plain text; an empty one isn't sent.
    #[test]
    fn time_and_an_agents_comment_go_to_the_feed() {
        let host = FakeHost::signed_in();
        host.answer("POST", "42/tickets/7/feed", 200, json!({ "ID": 1 }));
        TeamDynamixPlugin
            .ticket_time(
                &host,
                TicketTimeRequest {
                    key: String::from("7"),
                    seconds: 5400,
                    started: 0,
                    comment: String::from(" Swapped the fuser "),
                    lower_remaining: true,
                },
            )
            .unwrap();
        assert_eq!(
            host.last_body()["Comments"],
            "Spent 1h 30m: Swapped the fuser"
        );
        TeamDynamixPlugin
            .ticket_time(
                &host,
                TicketTimeRequest {
                    key: String::from("7"),
                    seconds: 600,
                    started: 0,
                    comment: String::new(),
                    lower_remaining: false,
                },
            )
            .unwrap();
        assert_eq!(host.last_body()["Comments"], "Spent 10m.");
        TeamDynamixPlugin
            .ticket_comment(
                &host,
                TicketCommentRequest {
                    key: String::from("TDX#7"),
                    text: String::from("**Fixed** <now>"),
                },
            )
            .unwrap();
        assert_eq!(
            host.last_body(),
            json!({ "Comments": "**Fixed** <now>", "IsPrivate": false, "IsRichHtml": false })
        );
        let before = host.sent.borrow().len();
        assert!(
            TeamDynamixPlugin
                .ticket_comment(
                    &host,
                    TicketCommentRequest {
                        key: String::from("7"),
                        text: String::from(" ")
                    }
                )
                .is_err()
        );
        assert!(
            TeamDynamixPlugin
                .ticket_comment(
                    &host,
                    TicketCommentRequest {
                        key: String::from("printer"),
                        text: String::from("x")
                    }
                )
                .is_err()
        );
        assert_eq!(host.sent.borrow().len(), before);
    }
}
