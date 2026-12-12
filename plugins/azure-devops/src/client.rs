//! Talks to Azure DevOps' REST API (7.1) with the user's personal access token, for the organization and project
//! the project's git remotes name (`dev.azure.com/{org}/{project}/_git/{repo}`, `{org}.visualstudio.com`, and their
//! SSH forms).
use taskproxy_plugin_sdk::{Error, Host, HttpRequest, Result, Value};

pub const TOKEN: &str = "azure_devops_token";
pub const API_VERSION: &str = "7.1";

/// A repository on Azure DevOps: its organization's address, project and name.
#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    /// `https://dev.azure.com/acme`, or `https://acme.visualstudio.com`.
    pub org: String,
    pub project: String,
    pub name: String,
}

impl Repo {
    /// The repository a git remote names, when it's on Azure DevOps.
    pub fn parse(url: &str) -> Option<Repo> {
        let url = url.trim().trim_end_matches('/');
        let decode = |s: &str| decode(s);
        if let Some(rest) = url
            .strip_prefix("git@ssh.dev.azure.com:v3/")
            .or_else(|| url.strip_prefix("ssh://git@ssh.dev.azure.com/v3/"))
        {
            let parts: Vec<&str> = rest.split('/').collect();
            if let [org, project, name] = parts[..] {
                return Some(Repo {
                    org: format!("https://dev.azure.com/{}", org_segment(org)?),
                    project: decode(project),
                    name: decode(name),
                });
            }
            return None;
        }
        let rest = url.strip_prefix("https://")?;
        // (A user name before the host, as `acme@dev.azure.com`, left out)
        let rest = rest.rsplit_once('@').map(|(_, r)| r).unwrap_or(rest);
        let parts: Vec<&str> = rest.split('/').collect();
        match parts[..] {
            ["dev.azure.com", org, project, "_git", name] => Some(Repo {
                org: format!("https://dev.azure.com/{}", org_segment(org)?),
                project: decode(project),
                name: decode(name),
            }),
            [host, project, "_git", name] if is_visual_studio(host) => Some(Repo {
                org: format!("https://{host}"),
                project: decode(project),
                name: decode(name),
            }),
            [host, _collection, project, "_git", name] if is_visual_studio(host) => Some(Repo {
                org: format!("https://{host}"),
                project: decode(project),
                name: decode(name),
            }),
            _ => None,
        }
    }

    /// The project's part of an API address.
    pub fn api(&self, path: &str) -> String {
        let sep = if path.contains('?') { '&' } else { '?' };
        format!(
            "{}/{}/_apis/{}{}api-version={}",
            self.org,
            encode(&self.project),
            path.trim_start_matches('/'),
            sep,
            API_VERSION
        )
    }

    /// An address of the organization's API, outside any project, as `projects/{project}/teams/{team}/members`.
    pub fn org_api(&self, path: &str) -> String {
        let sep = if path.contains('?') { '&' } else { '?' };
        format!(
            "{}/_apis/{}{}api-version={}",
            self.org,
            path.trim_start_matches('/'),
            sep,
            API_VERSION
        )
    }

    /// An address of a team's part of the project's API, as the Work API's `work/teamsettings/iterations`.
    pub fn team_api(&self, team: &str, path: &str) -> String {
        let sep = if path.contains('?') { '&' } else { '?' };
        format!(
            "{}/{}/{}/_apis/{}{}api-version={}",
            self.org,
            encode(&self.project),
            encode(team),
            path.trim_start_matches('/'),
            sep,
            API_VERSION
        )
    }

    /// The project's web address for a path, as `_workitems/edit/12`.
    pub fn web(&self, path: &str) -> String {
        format!(
            "{}/{}/{}",
            self.org,
            encode(&self.project),
            path.trim_start_matches('/')
        )
    }
}

/// Whether a remote's host is an organization's on visualstudio.com: a name alone, with no port and nothing that
/// would make the address another host's, since the token is sent there.
fn is_visual_studio(host: &str) -> bool {
    host.strip_suffix(".visualstudio.com").is_some_and(|name| {
        !name.is_empty()
            && !name.starts_with(['.', '-'])
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    })
}

/// An organization's name from a remote, for an address: decoded, then encoded, so nothing in it is read as more of
/// the address. `None` for a name that would leave the organization's own part of dev.azure.com.
fn org_segment(org: &str) -> Option<String> {
    let org = decode(org);
    (!org.is_empty() && org != "." && org != "..").then(|| encode(&org))
}

/// Whether an address Azure DevOps answered with is one of its own pages, over https: on dev.azure.com, or an
/// organization's on visualstudio.com.
pub fn is_azure_address(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .is_some_and(|host| host == "dev.azure.com" || is_visual_studio(host))
}

/// A remote's path segment decoded: every `%XX`, read as UTF-8 (`Caf%C3%A9` is `Café`).
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(b) = text
                .get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Text for an address's path.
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

/// Bytes as base64, for the token's basic authentication.
pub fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub struct AzureDevOps<'a> {
    pub host: &'a dyn Host,
    token: String,
}

impl<'a> AzureDevOps<'a> {
    /// `None` until the token is set.
    pub fn connect(host: &'a dyn Host) -> Result<Option<Self>> {
        Ok(host
            .var(TOKEN)?
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .map(|token| AzureDevOps { host, token }))
    }

    /// The Azure DevOps repository of the project: the selected repo's first, else any repo's.
    pub fn repo(&self) -> Result<Repo> {
        let repos = self.host.git_remotes()?;
        let mut ordered: Vec<_> = repos
            .iter()
            .filter(|r| r.selected)
            .chain(repos.iter().filter(|r| !r.selected))
            .collect();
        ordered.dedup_by_key(|r| r.repo.clone());
        ordered
            .iter()
            .flat_map(|r| r.remotes.iter().filter(|m| m.name == "origin").chain(r.remotes.iter().filter(|m| m.name != "origin")))
            .find_map(|m| Repo::parse(&m.url))
            .ok_or_else(|| Error::new("None of this project's git remotes is on Azure DevOps (dev.azure.com or visualstudio.com)."))
    }

    fn send(&self, request: HttpRequest) -> Result<Value> {
        let request = request
            .header(
                "Authorization",
                format!("Basic {}", base64(format!(":{}", self.token).as_bytes())),
            )
            .header("Accept", "application/json");
        let response = self.host.http(&request)?;
        // (A token Azure DevOps doesn't take is answered 203 with its sign-in page)
        if response.is_success() && response.status != 203 {
            return response.json();
        }
        let message = response
            .json()
            .ok()
            .and_then(|b| b.get("message").and_then(Value::as_str).map(String::from))
            .unwrap_or_default();
        Err(Error(match response.status {
            401 | 203 => String::from(
                "Azure DevOps did not accept the token. Check it in the plugin's settings, or create a new one if it expired.",
            ),
            403 => format!("Azure DevOps says the token may not do this. {message}")
                .trim()
                .to_string(),
            404 => String::from(
                "Azure DevOps could not find that. Check the token can read this project.",
            ),
            status if message.is_empty() => {
                format!("Azure DevOps answered with an error ({status}).")
            }
            _ => format!("Azure DevOps refused this: {message}"),
        }))
    }

    pub fn get(&self, url: String) -> Result<Value> {
        self.send(HttpRequest::new("GET", url))
    }

    pub fn post(&self, url: String, body: &Value) -> Result<Value> {
        self.send(HttpRequest::new("POST", url).json(body))
    }

    /// A JSON Patch, as work items are changed (`application/json-patch+json`).
    pub fn patch(&self, url: String, body: &Value) -> Result<Value> {
        self.send(
            HttpRequest::new("PATCH", url)
                .json(body)
                .header("Content-Type", "application/json-patch+json"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_name_their_organization_project_and_repository() {
        let want = Repo {
            org: String::from("https://dev.azure.com/acme"),
            project: String::from("Shop Front"),
            name: String::from("web"),
        };
        assert_eq!(
            Repo::parse("https://acme@dev.azure.com/acme/Shop%20Front/_git/web").as_ref(),
            Some(&want)
        );
        assert_eq!(
            Repo::parse("git@ssh.dev.azure.com:v3/acme/Shop%20Front/web").as_ref(),
            Some(&want)
        );
        assert_eq!(
            Repo::parse("https://acme.visualstudio.com/Shop/_git/web").map(|r| r.org),
            Some(String::from("https://acme.visualstudio.com"))
        );
        assert_eq!(Repo::parse("https://github.com/acme/web.git"), None);
        assert_eq!(
            want.api("wit/wiql"),
            "https://dev.azure.com/acme/Shop%20Front/_apis/wit/wiql?api-version=7.1"
        );
        assert_eq!(
            want.api("git/pullrequests?searchCriteria.status=active"),
            "https://dev.azure.com/acme/Shop%20Front/_apis/git/pullrequests?searchCriteria.status=active&api-version=7.1"
        );
        assert_eq!(
            Repo::parse("https://dev.azure.com/acme/Caf%C3%A9%20%28EU%29/_git/web")
                .map(|r| r.project),
            Some(String::from("Café (EU)"))
        );
        assert_eq!(base64(b":abc"), "OmFiYw==");
        assert_eq!(base64(b"ab"), "YWI=");
    }

    /// The token is sent to the organization a remote names, so a remote can only name Azure DevOps' own hosts.
    #[test]
    fn a_remote_never_names_another_host_as_the_organization() {
        for remote in [
            "https://evil.example#.visualstudio.com/Shop/_git/web",
            "https://evil.example?.visualstudio.com/Shop/_git/web",
            "https://evil.example:8443.visualstudio.com/Shop/_git/web",
            "https://evil.example\\.visualstudio.com/Shop/_git/web",
            "https://.visualstudio.com/Shop/_git/web",
            "https://dev.azure.com/../Shop/_git/web",
        ] {
            assert_eq!(Repo::parse(remote), None, "{remote}");
        }
        assert_eq!(
            Repo::parse("https://dev.azure.com/ac%20me%3Fx/Shop/_git/web").map(|r| r.org),
            Some(String::from("https://dev.azure.com/ac%20me%3Fx"))
        );
        assert_eq!(
            Repo::parse("git@ssh.dev.azure.com:v3/ac?me/Shop/web").map(|r| r.org),
            Some(String::from("https://dev.azure.com/ac%3Fme"))
        );
        assert!(is_azure_address(
            "https://dev.azure.com/acme/Shop/_build/results?buildId=9"
        ));
        assert!(is_azure_address(
            "https://acme.visualstudio.com/Shop/_build"
        ));
        for other in [
            "http://dev.azure.com/acme",
            "https://dev.azure.com.evil.example/acme",
            "https://evil.example/dev.azure.com",
            "https://dev.azure.com@evil.example/acme",
            "javascript:alert(1)",
        ] {
            assert!(!is_azure_address(other), "{other}");
        }
    }

    #[test]
    fn team_and_organization_addresses_are_made_from_the_repo() {
        let repo = Repo {
            org: String::from("https://dev.azure.com/acme"),
            project: String::from("Shop Front"),
            name: String::from("web"),
        };
        assert_eq!(
            repo.org_api("projects/Shop%20Front"),
            "https://dev.azure.com/acme/_apis/projects/Shop%20Front?api-version=7.1"
        );
        assert_eq!(
            repo.team_api(
                "Shop Team",
                "work/teamsettings/iterations?$timeframe=current"
            ),
            "https://dev.azure.com/acme/Shop%20Front/Shop%20Team/_apis/work/teamsettings/iterations?$timeframe=current&api-version=7.1"
        );
    }
}
