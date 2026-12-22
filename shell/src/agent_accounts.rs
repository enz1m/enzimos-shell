//! The agent programs people use in the Assistant with their own account.
//! The harness runs them; this asks it about their state.

use crate::{agent_harness, i18n::tr, tr};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

/// The provider kind the model picker gives an agent program.
pub const KIND: &str = "agent";

/// Provider name, program name, the company it belongs to and its command.
const AGENTS: [(&str, &str, &str, &str); 3] = [
    ("agent-codex", "Codex", "OpenAI", "codex"),
    ("agent-claude", "Claude Code", "Anthropic", "claude"),
    ("agent-antigravity", "Antigravity", "Google", "agy"),
];

pub fn ids() -> impl Iterator<Item = &'static str> {
    AGENTS.iter().map(|agent| agent.0)
}

#[must_use]
pub fn name(id: &str) -> Option<&'static str> {
    AGENTS
        .iter()
        .find(|agent| agent.0 == id)
        .map(|agent| agent.1)
}

#[must_use]
pub fn vendor(id: &str) -> &'static str {
    AGENTS
        .iter()
        .find(|agent| agent.0 == id)
        .map_or("", |agent| agent.2)
}

/// The programs that are already on this computer, wherever they came from.
fn found() -> Vec<&'static str> {
    let mut folders: Vec<_> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    folders.extend(std::env::home_dir().map(|home| home.join(".local/bin")));
    AGENTS
        .iter()
        .filter(|agent| folders.iter().any(|folder| folder.join(agent.3).is_file()))
        .map(|agent| agent.0)
        .collect()
}

/// One of the plan's usage windows.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub minutes: u64,
    pub used: f64,
    pub resets: Option<i64>,
    /// The models this limit covers, when the plan has others apart.
    pub models: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    pub id: String,
    pub installed: bool,
    /// Where the program is, and whether its company's installer keeps it.
    pub path: Option<String>,
    pub own: bool,
    pub version: Option<String>,
    /// The newer version its company offers.
    pub update: Option<String>,
    pub outdated: bool,
    pub signed_in: bool,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub windows: Vec<Window>,
    pub error: Option<String>,
}

impl Account {
    fn parse(row: &Value) -> Option<Self> {
        let text = |key: &str| {
            row[key]
                .as_str()
                .filter(|text| {
                    (1..=254).contains(&text.len()) && !text.chars().any(char::is_control)
                })
                .map(str::to_owned)
        };
        Some(Self {
            id: name(row["agent"].as_str()?).and_then(|_| text("agent"))?,
            installed: row["installed"] == true,
            path: text("path"),
            own: row["own"] == true,
            version: text("version"),
            update: text("update"),
            outdated: row["outdated"] == true,
            signed_in: row["signed_in"] == true,
            email: text("email"),
            plan: text("plan"),
            windows: row["limits"]
                .as_array()
                .into_iter()
                .flatten()
                .take(6)
                .filter_map(|window| {
                    Some(Window {
                        minutes: window["minutes"].as_u64()?,
                        used: window["used"].as_f64()?,
                        resets: window["resets"].as_i64(),
                        models: window["models"]
                            .as_str()
                            .filter(|name| {
                                name.len() <= 60 && !name.chars().any(char::is_control)
                            })
                            .map(str::to_owned),
                    })
                })
                .collect(),
            error: row["error"]
                .as_str()
                .map(|code| error(code).unwrap_or_else(|| code.to_owned())),
        })
    }
}

/// When a limit resets, in the user's time.
#[must_use]
pub fn reset_time(seconds: i64) -> Option<String> {
    let at = chrono::DateTime::from_timestamp(seconds, 0)?.with_timezone(&chrono::Local);
    let clock_24h = crate::settings::Store::from_environment()
        .and_then(|store| store.load().ok())
        .is_none_or(|settings| settings.session.clock_24h);
    Some(if at.date_naive() == chrono::Local::now().date_naive() {
        crate::i18n::time(&at, clock_24h)
    } else {
        crate::i18n::local_timestamp(at, clock_24h)
    })
}

/// The harness's `agent-<kind>:<provider>[:<detail>]` failures in the user's language.
#[must_use]
pub fn error(code: &str) -> Option<String> {
    let mut parts = code.strip_prefix("agent-")?.splitn(3, ':');
    let (kind, id) = (parts.next()?, parts.next()?);
    let detail = parts.next().unwrap_or_default();
    let name = name(id)?;
    Some(match kind {
        // Many of these messages begin with the program's name already.
        "error" if detail.starts_with(name) => detail.to_owned(),
        "error" if !detail.is_empty() => {
            tr!("shell-agent-account-error", "agent" => name, "message" => detail)
        }
        "limit" => match detail.parse().ok().and_then(reset_time) {
            Some(time) => tr!("shell-agent-account-limit-until", "agent" => name, "time" => time),
            None => tr!("shell-agent-account-limit", "agent" => name),
        },
        "not-installed" => tr!("shell-agent-account-not-installed", "agent" => name),
        "outdated" => tr!("shell-agent-account-outdated", "agent" => name),
        "stopped" if !detail.is_empty() => {
            tr!("shell-agent-account-stopped-with", "agent" => name, "message" => detail)
        }
        "signed-out" => tr!("shell-agent-account-signed-out", "agent" => name),
        "busy" => tr!("shell-agent-account-busy", "agent" => name),
        "no-answer" => tr!("shell-agent-account-no-answer", "agent" => name),
        "does-not-start" => tr!("shell-agent-account-does-not-start", "agent" => name),
        "install-failed" if !detail.is_empty() => {
            tr!("shell-agent-account-install-failed-with", "agent" => name, "message" => detail)
        }
        "install-failed" => tr!("shell-agent-account-install-failed", "agent" => name),
        "update-failed" if !detail.is_empty() => {
            tr!("shell-agent-account-update-failed-with", "agent" => name, "message" => detail)
        }
        "update-failed" => tr!("shell-agent-account-update-failed", "agent" => name),
        "updating" => tr!("shell-agent-account-is-updating", "agent" => name),
        "too-many" => tr("shell-agent-account-too-many").into(),
        "in-use" => tr!("shell-agent-account-in-use", "agent" => name),
        "foreign" => tr!("shell-agent-account-foreign", "agent" => name, "path" => detail),
        "sign-in-timeout" => tr!("shell-agent-account-sign-in-timeout", "agent" => name),
        _ => tr!("shell-agent-account-stopped", "agent" => name),
    })
}

/// Whether `text` is a failure that adding, updating or signing in to an account resolves.
#[must_use]
pub fn needs_account(text: &str) -> bool {
    ids().any(|id| {
        ["not-installed", "outdated", "signed-out"]
            .iter()
            .any(|kind| error(&format!("agent-{kind}:{id}")).as_deref() == Some(text))
    })
}

/// Antigravity signs in on a page it serves itself on this computer. The harness
/// accepts the same pages and passes them on in this form.
fn own_page(url: &str) -> bool {
    ["localhost", "127.0.0.1", "[::1]"].iter().any(|host| {
        url.strip_prefix("http://")
            .and_then(|rest| rest.strip_prefix(host))
            .and_then(|rest| rest.split_once("/onboarding"))
            .is_some_and(|(port, rest)| {
                (port.is_empty()
                    || port
                        .strip_prefix(':')
                        .is_some_and(|port| port.parse::<u16>().is_ok()))
                    && (rest.is_empty() || rest.starts_with(['?', '#']))
            })
    })
}

/// The kinds of account Claude Code signs in to, with their name and use.
pub const CLAUDE_ACCOUNTS: [(&str, &str, &str); 3] = [
    (
        "subscription",
        "shell-agent-claude-subscription",
        "shell-agent-claude-subscription-detail",
    ),
    (
        "console",
        "shell-agent-claude-console",
        "shell-agent-claude-console-detail",
    ),
    (
        "sso",
        "shell-agent-claude-sso",
        "shell-agent-claude-sso-detail",
    ),
];

/// Runs one `agents.*` operation. Dropping the future cancels it.
pub async fn request(method: &str, agent: &str) -> Result<Value, String> {
    call(json!({"method": method, "agent": agent}), |_| ()).await
}

/// Signs in with the agent's own program. `page` receives the company's
/// sign-in page. Dropping the future cancels it.
pub async fn sign_in(
    agent: &str,
    account: Option<&str>,
    page: impl FnMut(String),
) -> Result<(), String> {
    let mut body = json!({"method": "agents.sign_in", "agent": agent});
    if let Some(account) = account {
        body["account"] = json!(account);
    }
    call(body, page).await.map(|_| ())
}

async fn call(mut body: Value, mut page: impl FnMut(String)) -> Result<Value, String> {
    let unknown = || tr("shell-the-service-answered-in-an-unknown-form").to_owned();
    let silent = || tr("shell-the-service-did-not-answer").to_owned();
    let stream = agent_harness::connect()?;
    stream.set_nonblocking(true).map_err(|_| silent())?;
    let mut stream = tokio::net::UnixStream::from_std(stream).map_err(|_| silent())?;
    body["schema_version"] = json!(1);
    let mut line = body.to_string();
    line.push('\n');
    stream
        .write_all(line.as_bytes())
        .await
        .map_err(|_| silent())?;
    let mut reader = tokio::io::BufReader::new(stream.take(1 << 20));
    loop {
        let mut line = Vec::new();
        reader
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| silent())?;
        if line.is_empty() {
            return Err(silent());
        }
        let mut reply: Value = serde_json::from_slice(&line).map_err(|_| unknown())?;
        if reply["event"]["type"] == "sign_in.page" {
            let url = reply["event"]["url"].as_str().unwrap_or_default();
            if url.starts_with("https://") || own_page(url) {
                page(url.to_owned());
            }
            continue;
        }
        return match reply["ok"].as_bool() {
            Some(true) => Ok(reply["result"].take()),
            _ => Err(reply["error"].as_str().map_or_else(
                || tr("shell-the-service-refused-the-request").to_owned(),
                |code| {
                    error(code).unwrap_or_else(|| {
                        tr!("shell-the-service-refused", "arg0" => code.chars().take(160).collect::<String>())
                    })
                },
            )),
        };
    }
}

/// The accounts the user added, starting the harness if it is needed, and the
/// programs on this computer.
pub async fn read() -> (Result<Vec<Account>, String>, Vec<&'static str>) {
    let (added, found) = tokio::task::spawn_blocking(|| (added(), found()))
        .await
        .unwrap_or_default();
    (accounts(added).await, found)
}

async fn accounts(added: Vec<&'static str>) -> Result<Vec<Account>, String> {
    let mut accounts = Vec::new();
    if added.is_empty() {
        return Ok(accounts);
    }
    agent_harness::ready().await?;
    for id in added {
        accounts.push(status(id).await?);
    }
    Ok(accounts)
}

pub async fn status(id: &str) -> Result<Account, String> {
    let rows = request("agents.status", id).await?;
    Account::parse(&rows[0])
        .ok_or_else(|| tr("shell-the-service-answered-in-an-unknown-form").to_owned())
}

/// The agent providers in the Assistant's configuration.
#[must_use]
pub fn added() -> Vec<&'static str> {
    let config = agent_harness::load().ok().flatten().unwrap_or_default();
    let providers = agent_harness::summary(&config).providers;
    ids()
        .filter(|id| providers.iter().any(|provider| provider == id))
        .collect()
}

/// Adds or removes an agent provider without changing the default one,
/// unless it was the default.
pub fn set_added(id: &str, on: bool) -> Result<(), String> {
    agent_harness::ensure_starter_config()?;
    let before = agent_harness::load()?;
    let mut config = before.clone().unwrap_or_else(agent_harness::starter);
    let edit = if on {
        agent_harness::Edit::AddAgent(id.to_owned())
    } else {
        agent_harness::Edit::RemoveAgent(id.to_owned())
    };
    agent_harness::apply(&mut config, &edit)?;
    agent_harness::save(&config, before.as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn harness_failures_name_the_program_and_keep_its_words() {
        let shown = error("agent-error:agent-codex:Model x: not on this plan").unwrap();
        assert!(shown.contains("Codex") && shown.contains("Model x: not on this plan"));
        let named = "Codex could not finish sign-in.";
        assert_eq!(
            error(&format!("agent-error:agent-codex:{named}")).as_deref(),
            Some(named)
        );
        assert!(error("agent-limit:agent-codex:").unwrap().contains("Codex"));
        assert!(needs_account(
            &error("agent-signed-out:agent-codex").unwrap()
        ));
        assert_eq!(error("local-model-busy"), None);
        assert_eq!(error("agent-stopped:other"), None);
    }

    #[test]
    fn a_sign_in_page_of_the_program_is_on_this_computer() {
        for page in [
            "http://127.0.0.1:4000/onboarding?state=x",
            "http://localhost:4000/onboarding",
            "http://[::1]:4000/onboarding?state=x",
            "http://localhost/onboarding",
        ] {
            assert!(own_page(page), "{page}");
        }
        for page in [
            "http://localhost.example.com/onboarding",
            "http://localhost:4000@example.com/onboarding",
            "http://localhost:4000/other/onboarding",
            "http://localhost:4000/onboarding-other",
        ] {
            assert!(!own_page(page), "{page}");
        }
    }
}
