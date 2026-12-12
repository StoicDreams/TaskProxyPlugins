//! Talks to GitLab's REST API (v4) with the user's personal access token, on gitlab.com or the user's own GitLab
//! (the Server setting, a server variable, spec 0.1.7), for the project the project's git remotes name there
//! (`host/group/sub/project`, over https or SSH).
use std::cell::{Cell, RefCell};
use taskproxy_plugin_sdk::{Error, Host, HttpRequest, HttpResponse, Result, Value};

pub const TOKEN: &str = "gitlab_token";
/// The setting naming a GitLab of the user's own; empty, gitlab.com.
pub const SERVER_SETTING: &str = "gitlab_server";
/// gitlab.com, when no server of the user's own is named.
pub const SERVER: &str = "https://gitlab.com";

thread_local! {
    /// The server this call talks to (`https://host[:port]`), set when it connects; each call is a fresh instance.
    static SERVER_NOW: RefCell<String> = RefCell::new(SERVER.to_string());
}

/// The server this call talks to: gitlab.com, or the one named in the plugin's settings.
pub fn server() -> String {
    SERVER_NOW.with(|s| s.borrow().clone())
}

/// The server a Server setting names, as `https://host[:port]`: gitlab.com when empty; a host name or an https
/// address, never another scheme or one with a user name in it.
pub fn server_from(value: Option<&str>) -> Result<String> {
    let value = value
        .map(str::trim)
        .unwrap_or_default()
        .trim_end_matches('/');
    if value.is_empty() {
        return Ok(SERVER.to_string());
    }
    let rest = match value.split_once("://") {
        Some(("https", rest)) => rest,
        Some(_) => return Err(Error::new("The GitLab server needs an https address.")),
        None => value,
    };
    let host = rest.split('/').next().unwrap_or_default();
    if host.is_empty()
        || host.contains('@')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:".contains(c))
    {
        return Err(Error(format!("{value} isn't a GitLab server's address.")));
    }
    Ok(format!("https://{}", host.to_ascii_lowercase()))
}

/// The server's host and port (`git.example.com:8443`), and its host name alone, as SSH remotes name it.
fn server_hosts() -> (String, String) {
    let with_port = server().trim_start_matches("https://").to_string();
    let name = with_port.split(':').next().unwrap_or_default().to_string();
    (with_port, name)
}

/// A project on GitLab: its full path, groups and subgroups included (`acme/shop/web`).
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub path: String,
}

impl Project {
    /// The project a git remote names, when it's on the server this call talks to.
    pub fn parse(url: &str) -> Option<Project> {
        let (with_port, name) = server_hosts();
        let url = url.trim().trim_end_matches('/');
        let rest = if let Some(rest) = url.strip_prefix(&format!("git@{name}:")) {
            rest.to_string()
        } else if let Some(rest) = url.strip_prefix(&format!("ssh://git@{name}")) {
            // (`ssh://git@host/path`, or with SSH's own port, `ssh://git@host:2222/path`)
            let rest = rest
                .strip_prefix(':')
                .map(|r| r.split_once('/').map(|(_, p)| p).unwrap_or_default())
                .or_else(|| rest.strip_prefix('/'))?;
            rest.to_string()
        } else {
            let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
            // (A user name or token before the host, as `oauth2:x@gitlab.com`, left out; an `@` after the host is
            // part of another server's path, not a host)
            let host = host.rsplit_once('@').map(|(_, h)| h).unwrap_or(host);
            if !host.eq_ignore_ascii_case(&with_port) {
                return None;
            }
            path.to_string()
        };
        let path = rest.trim_end_matches(".git").trim_matches('/').to_string();
        (path.split('/').count() >= 2 && path.split('/').all(|p| !p.is_empty()))
            .then_some(Project { path })
    }

    /// An API address of the project's.
    pub fn api(&self, path: &str) -> String {
        let path = path.trim_start_matches('/');
        let base = format!("{}/api/v4/projects/{}", server(), encode(&self.path));
        if path.is_empty() {
            base
        } else {
            format!("{base}/{path}")
        }
    }

    /// The project's web address for a path, as `-/issues/12`.
    pub fn web(&self, path: &str) -> String {
        format!(
            "{}/{}/{}",
            server(),
            self.path,
            path.trim_start_matches('/')
        )
    }
}

/// Whether an address is on the server this call talks to, the only place the token goes.
pub fn on_server(url: &str) -> bool {
    url.strip_prefix(&server())
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Text for an address's path or query.
pub fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

pub struct GitLab<'a> {
    pub host: &'a dyn Host,
    token: String,
    /// How many more images this call asks GitLab for, and how much more of them it keeps (as base64), whichever
    /// pieces of markdown they are in: see `images::markdown`.
    pub images_left: Cell<usize>,
    pub image_room: Cell<usize>,
}

impl<'a> GitLab<'a> {
    /// `None` until the token is set.
    pub fn connect(host: &'a dyn Host) -> Result<Option<Self>> {
        let server = server_from(host.var(SERVER_SETTING)?.as_deref())?;
        SERVER_NOW.with(|s| *s.borrow_mut() = server);
        Ok(host
            .var(TOKEN)?
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(|token| GitLab {
                host,
                token,
                images_left: Cell::new(crate::images::CALL_IMAGES),
                image_room: Cell::new(crate::images::CALL_BASE64),
            }))
    }

    /// The GitLab project of the open project: the selected repo's first, else any repo's.
    pub fn project(&self) -> Result<Project> {
        let repos = self.host.git_remotes()?;
        let ordered: Vec<_> = repos
            .iter()
            .filter(|r| r.selected)
            .chain(repos.iter().filter(|r| !r.selected))
            .collect();
        ordered
            .iter()
            .flat_map(|r| {
                r.remotes
                    .iter()
                    .filter(|m| m.name == "origin")
                    .chain(r.remotes.iter().filter(|m| m.name != "origin"))
            })
            .find_map(|m| Project::parse(&m.url))
            .ok_or_else(|| {
                Error(format!(
                    "None of this project's git remotes is on {}.",
                    server().trim_start_matches("https://")
                ))
            })
    }

    /// Sends a request with the token, only ever to the server this call talks to, and turns GitLab's refusals into
    /// sentences.
    fn answer(&self, request: HttpRequest) -> Result<HttpResponse> {
        if !on_server(&request.url) {
            return Err(Error(format!(
                "The GitLab token is only sent to {}, not to {}.",
                server(),
                request.url
            )));
        }
        let response = self.host.http(
            &request
                .header("PRIVATE-TOKEN", self.token.clone())
                .header("Accept", "application/json"),
        )?;
        if response.is_success() {
            return Ok(response);
        }
        let message = response
            .json()
            .ok()
            .and_then(|b| {
                b.get("message").or_else(|| b.get("error")).map(|m| {
                    m.as_str()
                        .map(String::from)
                        .unwrap_or_else(|| m.to_string())
                })
            })
            .unwrap_or_default();
        Err(Error(match response.status {
            401 => String::from(
                "GitLab did not accept the token. Check it in the plugin's settings, or create a new one if it expired.",
            ),
            403 => format!("GitLab says the token may not do this. {message}")
                .trim()
                .to_string(),
            404 => {
                String::from("GitLab could not find that. Check the token can read this project.")
            }
            status if message.is_empty() => format!("GitLab answered with an error ({status})."),
            _ => format!("GitLab refused this: {message}"),
        }))
    }

    fn send(&self, request: HttpRequest) -> Result<Value> {
        self.answer(request)?.json()
    }

    /// An answer that is text, such as a job's log.
    pub fn get_text(&self, url: String) -> Result<String> {
        Ok(self.answer(HttpRequest::new("GET", url))?.body)
    }

    /// An answer that is a file, such as an image, as base64.
    pub fn get_base64(&self, url: String) -> Result<String> {
        Ok(self.answer(HttpRequest::new("GET", url).base64())?.body)
    }

    pub fn get(&self, url: String) -> Result<Value> {
        self.send(HttpRequest::new("GET", url))
    }

    pub fn post(&self, url: String, body: &Value) -> Result<Value> {
        self.send(HttpRequest::new("POST", url).json(body))
    }

    pub fn put(&self, url: String, body: &Value) -> Result<Value> {
        self.send(HttpRequest::new("PUT", url).json(body))
    }

    /// The signed-in user's id.
    pub fn me(&self) -> Result<u64> {
        self.get(format!("{}/api/v4/user", server()))?["id"]
            .as_u64()
            .ok_or_else(|| Error::new("GitLab didn't say who the token is for."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_name_their_project_with_its_groups() {
        let project = Project {
            path: String::from("acme/shop/web"),
        };
        let want = Some(project.clone());
        assert_eq!(Project::parse("https://gitlab.com/acme/shop/web.git"), want);
        assert_eq!(
            Project::parse("https://oauth2:secret@gitlab.com/acme/shop/web"),
            want
        );
        assert_eq!(Project::parse("git@gitlab.com:acme/shop/web.git"), want);
        assert_eq!(
            Project::parse("ssh://git@gitlab.com/acme/shop/web.git"),
            want
        );
        assert_eq!(
            Project::parse("https://gitlab.example.com/acme/web.git"),
            None,
            "another server: not this one"
        );
        assert_eq!(Project::parse("https://github.com/acme/web.git"), None);
        assert_eq!(Project::parse("https://gitlab.com/acme"), None);
        assert_eq!(
            project.api(""),
            "https://gitlab.com/api/v4/projects/acme%2Fshop%2Fweb",
            "the project itself, no trailing slash"
        );
        assert_eq!(
            project.api("issues?state=opened"),
            "https://gitlab.com/api/v4/projects/acme%2Fshop%2Fweb/issues?state=opened"
        );
    }

    /// A remote on another server whose path names this one isn't this server's project.
    #[test]
    fn another_servers_path_naming_this_server_is_not_its_project() {
        assert_eq!(
            Project::parse("https://example.com/me@gitlab.com/acme/shop.git"),
            None
        );
        assert_eq!(
            Project::parse("https://example.com/@gitlab.com/acme/shop"),
            None
        );
        assert_eq!(
            Project::parse("https://GitLab.com/acme/shop.git"),
            Some(Project {
                path: String::from("acme/shop")
            })
        );
    }

    /// The token goes only to gitlab.com: not to another host, nor one whose name only starts the same.
    #[test]
    fn the_token_is_sent_only_to_gitlab_com() {
        assert!(on_server("https://gitlab.com/api/v4/user"));
        assert!(!on_server("https://gitlab.com.example.net/api/v4/user"));
        assert!(!on_server("https://gitlab.example.com/uploads/x.png"));
        assert!(!on_server("http://gitlab.com/api/v4/user"));
    }

    /// A GitLab of the user's own (the Server setting): its remotes name its projects, and the token goes only there.
    #[test]
    fn a_server_of_your_own_is_reached_and_only_it() {
        assert_eq!(server_from(None).unwrap(), SERVER);
        assert_eq!(
            server_from(Some(" https://Git.Example.com:8443/gitlab/ ")).unwrap(),
            "https://git.example.com:8443"
        );
        assert_eq!(
            server_from(Some("git.example.com")).unwrap(),
            "https://git.example.com"
        );
        assert!(server_from(Some("http://git.example.com")).is_err());
        assert!(server_from(Some("https://me@git.example.com")).is_err());
        SERVER_NOW.with(|s| *s.borrow_mut() = String::from("https://git.example.com:8443"));
        let project = Project {
            path: String::from("acme/web"),
        };
        let want = Some(project.clone());
        assert_eq!(
            Project::parse("https://git.example.com:8443/acme/web.git"),
            want
        );
        assert_eq!(Project::parse("git@git.example.com:acme/web.git"), want);
        assert_eq!(
            Project::parse("ssh://git@git.example.com:2222/acme/web.git"),
            want
        );
        assert_eq!(
            Project::parse("https://gitlab.com/acme/web.git"),
            None,
            "gitlab.com isn't this server"
        );
        assert_eq!(
            project.api("issues"),
            "https://git.example.com:8443/api/v4/projects/acme%2Fweb/issues"
        );
        assert!(on_server("https://git.example.com:8443/api/v4/user"));
        assert!(
            !on_server("https://git.example.com/api/v4/user"),
            "another port"
        );
        assert!(!on_server("https://gitlab.com/api/v4/user"));
        SERVER_NOW.with(|s| *s.borrow_mut() = SERVER.to_string());
        let host = crate::testing::FakeHost::connected();
        let gl = GitLab::connect(&host).unwrap().unwrap();
        assert!(
            gl.get(String::from("https://elsewhere.example.com/a.png"))
                .is_err()
        );
        assert!(host.sent.borrow().is_empty(), "nothing was sent");
    }
}
