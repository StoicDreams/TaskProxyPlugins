//! Talks to TeamDynamix's Web API on the organization's own server (the Server setting, a server variable, spec
//! 0.1.7), signed in with a user name and password (`auth`) or, when the user name is a BEID, with that BEID and a web
//! services key (`auth/loginadmin`). The bearer token it answers is kept in the plugin's storage with the time it was
//! given and used until TeamDynamix refuses it or it is nearly a day old.
use std::cell::RefCell;
use taskproxy_plugin_sdk::{Error, Host, HttpRequest, HttpResponse, Result, Value, json};

/// The organization's TeamDynamix server.
pub const SERVER_SETTING: &str = "tdx_server";
/// The ticketing application's id.
pub const APP_SETTING: &str = "tdx_app_id";
/// A user name, or a BEID for a web services key.
pub const USER_SETTING: &str = "tdx_user";
/// The password, or the web services key.
pub const SECRET_SETTING: &str = "tdx_secret";

/// Where the sign-in's token is kept in the plugin's storage.
const SESSION_KEY: &str = "session";
/// How long a token is used before signing in again: TeamDynamix's last a day.
pub const SESSION_MS: u64 = 23 * 60 * 60 * 1000;

/// The organization's TeamDynamix: `https://host[:port]`, and whether it is the sandbox (`/SBTDWebApi`).
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub origin: String,
    pub sandbox: bool,
}

impl Server {
    /// An address of the Web API, as `auth/getuser` or `{appId}/tickets/search`.
    pub fn api(&self, path: &str) -> String {
        format!(
            "{}/{}/api/{}",
            self.origin,
            if self.sandbox {
                "SBTDWebApi"
            } else {
                "TDWebApi"
            },
            path.trim_start_matches('/')
        )
    }

    /// An address of TeamDynamix's own pages, as a ticket's.
    pub fn web(&self, path: &str) -> String {
        format!(
            "{}/{}/{}",
            self.origin,
            if self.sandbox { "SBTDNext" } else { "TDNext" },
            path.trim_start_matches('/')
        )
    }

    /// Whether an address is on this server, the only place the sign-in and its token go.
    pub fn owns(&self, url: &str) -> bool {
        url.strip_prefix(&self.origin)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// The server a Server setting names: a host name (`yourorg.teamdynamix.com`) or an https address, its path ending in
/// `SBTDWebApi` for the sandbox. Never another scheme or an address with a user name in it.
pub fn server_from(value: &str) -> Result<Server> {
    let value = value.trim().trim_end_matches('/');
    let rest = match value.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => rest,
        Some(_) => return Err(Error::new("The TeamDynamix server needs an https address.")),
        None => value,
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    // A name of letters, digits, dots and dashes, then at most a port's number: nothing else, so the address can
    // only be read as this host's.
    let (name, port) = host.split_once(':').unwrap_or((host, "443"));
    if name.is_empty()
        || name.starts_with(['.', '-'])
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        || port.parse::<u16>().is_err()
    {
        return Err(Error(format!(
            "{value} isn't a TeamDynamix server's address, such as yourorg.teamdynamix.com."
        )));
    }
    let sandbox = path.split('/').any(|part| {
        part.eq_ignore_ascii_case("SBTDWebApi") || part.eq_ignore_ascii_case("SBTDNext")
    });
    Ok(Server {
        origin: format!("https://{}", host.to_ascii_lowercase()),
        sandbox,
    })
}

/// Whether text is a GUID (`8-4-4-4-12` hex digits), as a BEID is.
pub fn is_guid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(part, len)| part.len() == len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// How the plugin signs in.
#[derive(Clone, Debug, PartialEq)]
pub enum SignIn {
    /// A person's user name and password (`POST auth`).
    User { name: String, password: String },
    /// An organization's BEID and web services key (`POST auth/loginadmin`), a service account rather than a person.
    Admin { beid: String, key: String },
}

impl SignIn {
    /// A BEID signs in with its web services key; anything else is a user name with its password.
    pub fn from(user: &str, secret: &str) -> SignIn {
        let user = user.trim();
        if is_guid(user) {
            SignIn::Admin {
                beid: user.to_string(),
                key: secret.to_string(),
            }
        } else {
            SignIn::User {
                name: user.to_string(),
                password: secret.to_string(),
            }
        }
    }

    /// Who signs in, without the secret: the token kept is used only for the same server and sign-in.
    fn who(&self) -> &str {
        match self {
            SignIn::User { name, .. } => name,
            SignIn::Admin { beid, .. } => beid,
        }
    }

    fn what(&self) -> &'static str {
        match self {
            SignIn::User { .. } => "user name and password",
            SignIn::Admin { .. } => "BEID and web services key",
        }
    }
}

pub struct Tdx<'a> {
    pub host: &'a dyn Host,
    pub server: Server,
    pub app_id: u64,
    pub sign_in: SignIn,
    token: RefCell<Option<String>>,
}

/// A setting's value, trimmed, `None` when empty.
fn setting(host: &dyn Host, key: &str) -> Result<Option<String>> {
    Ok(host
        .var(key)?
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty()))
}

impl<'a> Tdx<'a> {
    /// `None` until the server, the application's id, and the sign-in are all set.
    pub fn connect(host: &'a dyn Host) -> Result<Option<Self>> {
        let (Some(server), Some(app), Some(user), Some(secret)) = (
            setting(host, SERVER_SETTING)?,
            setting(host, APP_SETTING)?,
            setting(host, USER_SETTING)?,
            host.var(SECRET_SETTING)?.filter(|s| !s.trim().is_empty()),
        ) else {
            return Ok(None);
        };
        let server = server_from(&server)?;
        let app_id = app.parse::<u64>().map_err(|_| Error(format!("The TeamDynamix application id is a number, as in a ticket's address (/Apps/42/Tickets), not {app}.")))?;
        Ok(Some(Tdx {
            host,
            server,
            app_id,
            sign_in: SignIn::from(&user, &secret),
            token: RefCell::new(None),
        }))
    }

    /// Who the kept token is for: this server and sign-in.
    fn session_for(&self) -> String {
        format!("{}|{}", self.server.origin, self.sign_in.who())
    }

    /// The token kept from an earlier call, while it's for this sign-in and less than a day old.
    fn kept_token(&self) -> Result<Option<String>> {
        let Some(kept) = self.host.store_get(SESSION_KEY)? else {
            return Ok(None);
        };
        let now = self.host.now_ms()?;
        let at = kept["at"].as_u64().unwrap_or(0);
        let fresh = kept["for"].as_str() == Some(self.session_for().as_str())
            && now >= at
            && now - at < SESSION_MS;
        Ok(kept["token"].as_str().filter(|_| fresh).map(String::from))
    }

    /// Signs in and keeps the token. Its errors never hold the password or key, nor what TeamDynamix answered.
    fn sign_in_now(&self) -> Result<String> {
        let (url, body) = match &self.sign_in {
            SignIn::User { name, password } => (
                self.server.api("auth"),
                json!({ "UserName": name, "Password": password }),
            ),
            SignIn::Admin { beid, key } => (
                self.server.api("auth/loginadmin"),
                json!({ "BEID": beid, "WebServicesKey": key }),
            ),
        };
        let response = self.host.http(&HttpRequest::new("POST", url).json(&body))?;
        let token = response.body.trim().trim_matches('"').to_string();
        if !response.is_success() || token.is_empty() || token.chars().any(char::is_whitespace) {
            return Err(Error(match response.status {
                400 | 401 | 403 => format!(
                    "TeamDynamix did not accept the {}. Check them in the plugin's settings.",
                    self.sign_in.what()
                ),
                429 => {
                    String::from("TeamDynamix is limiting sign-ins for now. Try again in a minute.")
                }
                status if response.is_success() => {
                    format!("TeamDynamix's sign-in answered without a token ({status}).")
                }
                status => format!("TeamDynamix's sign-in answered with an error ({status})."),
            }));
        }
        self.host.store_set(
            SESSION_KEY,
            Some(json!({ "token": token, "at": self.host.now_ms()?, "for": self.session_for() })),
        )?;
        *self.token.borrow_mut() = Some(token.clone());
        Ok(token)
    }

    /// The token to send: this call's, the kept one, or a new sign-in's.
    fn token(&self) -> Result<(String, bool)> {
        if let Some(token) = self.token.borrow().clone() {
            return Ok((token, false));
        }
        if let Some(token) = self.kept_token()? {
            *self.token.borrow_mut() = Some(token.clone());
            return Ok((token, true));
        }
        Ok((self.sign_in_now()?, false))
    }

    /// Sends a request with the token, only ever to the server, signing in again once when a kept token is refused,
    /// and turns TeamDynamix's refusals into sentences.
    fn answer(&self, request: HttpRequest) -> Result<HttpResponse> {
        if !self.server.owns(&request.url) {
            return Err(Error(format!(
                "The TeamDynamix sign-in is only sent to {}.",
                self.server.origin
            )));
        }
        let (token, kept) = self.token()?;
        let send = |token: &str| {
            self.host.http(
                &request
                    .clone()
                    .header("Authorization", format!("Bearer {token}"))
                    .header("Accept", "application/json"),
            )
        };
        let mut response = send(&token)?;
        if response.status == 401 && kept {
            response = send(&self.sign_in_now()?)?;
        }
        if response.is_success() {
            return Ok(response);
        }
        if response.status == 401 {
            // (Not kept for the next call either)
            self.host.store_set(SESSION_KEY, None)?;
        }
        let message = response
            .json()
            .ok()
            .and_then(|b| {
                b.get("Message")
                    .or_else(|| b.get("message"))
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .unwrap_or_default();
        Err(Error(match response.status {
            401 => format!(
                "TeamDynamix did not accept the {}. Check them in the plugin's settings.",
                self.sign_in.what()
            ),
            403 => format!("TeamDynamix says your account may not do this. {message}")
                .trim()
                .to_string(),
            404 => format!(
                "TeamDynamix could not find that. Check the application id ({}) and that your account can see it.",
                self.app_id
            ),
            429 => String::from("TeamDynamix is limiting requests for now. Try again in a minute."),
            status if message.is_empty() => {
                format!("TeamDynamix answered with an error ({status}).")
            }
            _ => format!("TeamDynamix refused this: {message}"),
        }))
    }

    /// An address of the ticketing application's API, as `tickets/search`.
    pub fn app(&self, path: &str) -> String {
        self.server
            .api(&format!("{}/{}", self.app_id, path.trim_start_matches('/')))
    }

    /// A ticket's page on TeamDynamix.
    pub fn ticket_url(&self, id: u64) -> String {
        self.server.web(&format!(
            "Apps/{}/Tickets/TicketDet?TicketID={id}",
            self.app_id
        ))
    }

    pub fn get(&self, url: String) -> Result<Value> {
        self.answer(HttpRequest::new("GET", url))?.json()
    }

    pub fn post(&self, url: String, body: &Value) -> Result<Value> {
        self.answer(HttpRequest::new("POST", url).json(body))?
            .json()
    }

    /// The signed-in person's UID, or `None` for a web services key, which signs in as a service account.
    pub fn me(&self) -> Result<Option<String>> {
        if matches!(self.sign_in, SignIn::Admin { .. }) {
            return Ok(None);
        }
        let user = self.get(self.server.api("auth/getuser"))?;
        Ok(user["UID"]
            .as_str()
            .filter(|uid| !uid.is_empty())
            .map(String::from))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::FakeHost;

    #[test]
    fn the_server_setting_names_the_api_and_the_web_pages() {
        let server = server_from(" https://YourOrg.TeamDynamix.com/ ").unwrap();
        assert_eq!(
            server,
            Server {
                origin: String::from("https://yourorg.teamdynamix.com"),
                sandbox: false
            }
        );
        assert_eq!(
            server.api("auth/getuser"),
            "https://yourorg.teamdynamix.com/TDWebApi/api/auth/getuser"
        );
        assert_eq!(
            server.web("Apps/42/Tickets/TicketDet?TicketID=7"),
            "https://yourorg.teamdynamix.com/TDNext/Apps/42/Tickets/TicketDet?TicketID=7"
        );
        assert_eq!(
            server_from("tdx.example.edu:8443").unwrap().origin,
            "https://tdx.example.edu:8443"
        );
        let sandbox = server_from("https://yourorg.teamdynamix.com/SBTDWebApi").unwrap();
        assert_eq!(
            sandbox.api("auth"),
            "https://yourorg.teamdynamix.com/SBTDWebApi/api/auth"
        );
        assert!(server_from("http://yourorg.teamdynamix.com").is_err());
        assert!(server_from("https://me@yourorg.teamdynamix.com").is_err());
        // A port is a number, and the host a name: nothing that reads as another host.
        for wrong in [
            "https:yourorg.teamdynamix.com",
            "tdx.example.edu:8443:1",
            "tdx.example.edu:port",
            "tdx.example.edu:",
            ":8443",
            "tdx.example.edu:99999",
        ] {
            assert!(server_from(wrong).is_err(), "{wrong}");
        }
        assert!(server.owns("https://yourorg.teamdynamix.com/TDWebApi/api/auth"));
        assert!(!server.owns("https://yourorg.teamdynamix.com.example.net/TDWebApi/api/auth"));
        assert!(!server.owns("https://elsewhere.example.com/TDWebApi/api/auth"));
    }

    /// A BEID signs in with its web services key at `auth/loginadmin`; a user name with its password at `auth`.
    #[test]
    fn a_beid_signs_in_with_its_key_and_a_user_with_a_password() {
        assert!(is_guid("0f8e2a3b-1c2d-4e5f-8a9b-0c1d2e3f4a5b"));
        assert!(!is_guid("sam@example.edu") && !is_guid("0f8e2a3b-1c2d-4e5f-8a9b"));
        let host = FakeHost::connected();
        host.text("POST", "auth", 200, "user-token");
        host.answer("GET", "auth/getuser", 200, json!({ "UID": "u-1" }));
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        assert_eq!(tdx.me().unwrap().as_deref(), Some("u-1"));
        let sent = host.sent.borrow().clone();
        assert_eq!(
            serde_json::from_str::<Value>(sent[0].body.as_deref().unwrap()).unwrap(),
            json!({ "UserName": "sam", "Password": "hunter2" })
        );
        assert_eq!(
            sent[1].headers.get("Authorization").map(String::as_str),
            Some("Bearer user-token")
        );
        let host = FakeHost::admin();
        host.text("POST", "auth/loginadmin", 200, "admin-token");
        host.answer("GET", "42/tickets/statuses", 200, json!([]));
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        assert_eq!(tdx.me().unwrap(), None, "a service account is nobody's");
        tdx.get(tdx.app("tickets/statuses")).unwrap();
        let body: Value =
            serde_json::from_str(host.sent.borrow()[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({ "BEID": FakeHost::BEID, "WebServicesKey": "key-1" })
        );
    }

    /// The token is kept with its time and reused; a refused one signs in again once; an old one isn't sent.
    #[test]
    fn the_token_is_kept_until_refused_or_a_day_old() {
        let host = FakeHost::connected();
        host.text("POST", "auth", 200, "first");
        host.answer("GET", "42/tickets/statuses", 200, json!([]));
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        tdx.get(tdx.app("tickets/statuses")).unwrap();
        // The next call (a fresh instance) uses the kept token, without signing in
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        tdx.get(tdx.app("tickets/statuses")).unwrap();
        let sent: Vec<String> = host.sent.borrow().iter().map(|r| r.url.clone()).collect();
        assert_eq!(
            sent.iter().filter(|u| u.ends_with("/api/auth")).count(),
            1,
            "{sent:?}"
        );
        // Refused: signs in again and sends it again with the new token
        host.statuses.borrow_mut().push(401);
        host.text("POST", "auth", 200, "second");
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        tdx.get(tdx.app("tickets/statuses")).unwrap();
        let last = host.sent.borrow().last().unwrap().clone();
        assert_eq!(
            last.headers.get("Authorization").map(String::as_str),
            Some("Bearer second")
        );
        assert_eq!(host.store.borrow()["session"]["token"], "second");
        // A day later the kept token isn't used
        *host.now.borrow_mut() += SESSION_MS;
        host.text("POST", "auth", 200, "third");
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        tdx.get(tdx.app("tickets/statuses")).unwrap();
        assert_eq!(
            host.sent
                .borrow()
                .last()
                .unwrap()
                .headers
                .get("Authorization")
                .map(String::as_str),
            Some("Bearer third")
        );
        // Another sign-in's token isn't used either
        host.store.borrow_mut().insert(String::from("session"), json!({ "token": "theirs", "at": *host.now.borrow(), "for": "https://tdx.example.edu|lee" }));
        host.text("POST", "auth", 200, "fourth");
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        tdx.get(tdx.app("tickets/statuses")).unwrap();
        assert_eq!(
            host.sent
                .borrow()
                .last()
                .unwrap()
                .headers
                .get("Authorization")
                .map(String::as_str),
            Some("Bearer fourth")
        );
    }

    /// A refused sign-in says which settings to check, never the password or what TeamDynamix answered; nothing goes
    /// to another host.
    #[test]
    fn a_refused_sign_in_never_shows_the_secret() {
        let host = FakeHost::connected();
        host.text("POST", "auth", 401, "Invalid password hunter2 for sam");
        let tdx = Tdx::connect(&host).unwrap().unwrap();
        let err = tdx.get(tdx.app("tickets/statuses")).unwrap_err().0;
        assert!(
            err.contains("user name and password") && !err.contains("hunter2"),
            "{err}"
        );
        assert!(host.store.borrow().get("session").is_none());
        let before = host.sent.borrow().len();
        assert!(
            tdx.get(String::from(
                "https://elsewhere.example.com/TDWebApi/api/auth/getuser"
            ))
            .is_err()
        );
        assert_eq!(host.sent.borrow().len(), before, "nothing was sent");
        let mut host = FakeHost::connected();
        host.vars
            .insert(APP_SETTING.to_string(), String::from("tickets"));
        assert!(
            Tdx::connect(&host)
                .err()
                .unwrap()
                .0
                .contains("application id is a number")
        );
    }
}
