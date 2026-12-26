//! Configuration and private-socket client for the enzimOS agent harness.
//! The harness owns sessions, tool execution and approval decisions.

use enzimos_shell::i18n::tr;
use enzimos_shell::tr;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::Duration,
};

pub mod terminal;

const MAX_FRAME: usize = 1 << 20;
const MAX_CONFIG: u64 = 65536;
pub const UNIT: &str = "enzimos-agent-harness.service";

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

#[must_use]
pub fn config_path() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| Some(home()?.join(".config")))?;
    Some(config.join("enzimos/agent-harness.json"))
}

#[must_use]
pub fn socket_path() -> Option<PathBuf> {
    Some(runtime_dir()?.join("enzimos-agent-harness/service.sock"))
}

fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn stop_marker() -> Result<PathBuf, String> {
    runtime_dir()
        .map(|dir| dir.join("enzimos-agent-harness.stopped"))
        .ok_or_else(|| tr("shell-no-runtime-folder").to_owned())
}

/// Whether the harness is installed on this system.
#[must_use]
pub fn installed() -> bool {
    Path::new("/usr/bin/enzimos-agent-harness").is_file()
}

/// A new configuration: the local provider only, no workspace, no action
/// without asking, no MCP server.
#[must_use]
pub fn starter() -> Value {
    let uid = rustix::process::getuid().as_raw();
    let skills = home()
        .map(|home| {
            home.join(".config/enzimos/skills")
                .to_string_lossy()
                .into_owned()
        })
        .unwrap_or_default();
    json!({
        "gateway_socket": format!("/run/user/{uid}/enzimos-ai-gateway/service.sock"),
        "providers": ["local"],
        "default_provider": "local",
        "profiles": {"default": {"workspace_roots": []}},
        "skill_directories": [skills],
        "writable_skill_directories": [skills],
        "mcp_servers": {}
    })
}

/// The stored configuration, `None` when there is none yet.
pub fn load() -> Result<Option<Value>, String> {
    let path = config_path().ok_or_else(|| tr("shell-no-home-folder"))?;
    load_at(&path)
}

fn load_at(path: &Path) -> Result<Option<Value>, String> {
    let file = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags((rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(tr("shell-the-assistant-configuration-cannot-be-read").into());
        }
    };
    let metadata = file
        .metadata()
        .map_err(|_| tr("shell-the-assistant-configuration-cannot-be-read"))?;
    if !metadata.is_file()
        || metadata.uid() != rustix::process::getuid().as_raw()
        || metadata.mode() & 0o077 != 0
        || metadata.len() > MAX_CONFIG
    {
        return Err(
            tr("shell-the-assistant-configuration-must-be-a-private-file-owned-by-you").into(),
        );
    }
    let mut text = String::new();
    file.take(MAX_CONFIG + 1)
        .read_to_string(&mut text)
        .map_err(|_| tr("shell-the-assistant-configuration-cannot-be-read"))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| tr("shell-the-assistant-configuration-is-not-valid-json"))?;
    value
        .is_object()
        .then_some(Some(value))
        .ok_or_else(|| tr("shell-the-assistant-configuration-is-not-an-object").into())
}

/// Writes the configuration atomically, private to this user.
pub fn save(value: &Value, expected: Option<&Value>) -> Result<(), String> {
    let path = config_path().ok_or_else(|| tr("shell-no-home-folder"))?;
    let home = home().ok_or_else(|| tr("shell-no-home-folder"))?;
    save_checked(&path, &home, value, expected)
}

// Serialize cooperating writers and reject stale edits, particularly one made
// before another window revoked terminal access.
fn save_checked(
    path: &Path,
    home: &Path,
    value: &Value,
    expected: Option<&Value>,
) -> Result<(), String> {
    let directory = path
        .parent()
        .ok_or_else(|| tr("shell-no-configuration-folder"))?;
    std::fs::create_dir_all(directory)
        .map_err(|_| tr("shell-the-configuration-folder-cannot-be-created"))?;
    let guard = std::fs::File::open(directory)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    guard
        .lock()
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    if load_at(path)?.as_ref() != expected {
        return Err(tr("shell-agent-config-changed").into());
    }
    if expected.is_some() && !terminal::writable(path) {
        return Err(tr("shell-agent-terminal-locked").into());
    }
    save_at(path, home, value)
}

fn save_at(path: &Path, home: &Path, value: &Value) -> Result<(), String> {
    let directory = path
        .parent()
        .ok_or_else(|| tr("shell-no-configuration-folder"))?;
    std::fs::create_dir_all(directory)
        .map_err(|_| tr("shell-the-configuration-folder-cannot-be-created"))?;
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))
        .map_err(|_| tr("shell-the-configuration-folder-cannot-be-made-private"))?;
    let text = serde_json::to_vec_pretty(value)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    if text.len() as u64 > MAX_CONFIG {
        return Err(tr("shell-the-configuration-is-too-large").into());
    }
    // The service requires skill directories to exist before saving the configuration.
    for folder in value["skill_directories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let folder = Path::new(folder);
        if !folder.is_absolute() {
            return Err(tr("shell-a-skill-folder-cannot-be-created").into());
        }
        if folder.starts_with(home) && !folder.exists() {
            let ancestor = folder
                .ancestors()
                .find(|path| path.exists())
                .and_then(|path| path.canonicalize().ok());
            let home = home
                .canonicalize()
                .map_err(|_| tr("shell-a-skill-folder-cannot-be-created"))?;
            if folder
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
                || !ancestor.is_some_and(|path| path.starts_with(&home))
            {
                return Err(tr("shell-a-skill-folder-cannot-be-created").into());
            }
            std::fs::create_dir_all(folder)
                .map_err(|_| tr("shell-a-skill-folder-cannot-be-created"))?;
            std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))
                .map_err(|_| tr("shell-a-skill-folder-cannot-be-made-private"))?;
        }
        if !std::fs::metadata(folder).is_ok_and(|m| m.is_dir()) {
            return Err(tr("shell-a-skill-folder-cannot-be-created").into());
        }
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    temporary
        .as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    temporary
        .write_all(&text)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    temporary
        .as_file()
        .sync_all()
        .map_err(|_| tr("shell-the-configuration-cannot-be-written"))?;
    temporary
        .persist(path)
        .map(drop)
        .map_err(|_| tr("shell-the-configuration-cannot-be-written").to_owned())?;
    std::fs::File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(|_| tr("shell-configuration-published-durability-unknown").to_owned())?;
    Ok(())
}

/// The tool approval mode requested by the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ApprovalMode {
    #[default]
    Ask,
    WorkspaceEdits,
    AllowAll,
}

impl ApprovalMode {
    /// The modes offered in the approval selector.
    pub const ALL: [Self; 3] = [Self::Ask, Self::WorkspaceEdits, Self::AllowAll];

    /// Decode a service value, using Ask for missing or unrecognized values.
    #[must_use]
    pub fn read(value: &Value) -> Self {
        match value.as_str() {
            Some("workspace_edits") => Self::WorkspaceEdits,
            Some("full_send" | "allow_all") => Self::AllowAll,
            _ => Self::Ask,
        }
    }

    /// Stable key shared by the preference file and harness protocol. Allow all
    /// keeps the `full_send` key it had under its earlier name.
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::WorkspaceEdits => "workspace_edits",
            Self::AllowAll => "full_send",
        }
    }

    /// Localized label for Settings and chat controls.
    #[must_use]
    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Ask => "shell-agent-approval-ask",
            Self::WorkspaceEdits => "shell-agent-approval-edits",
            Self::AllowAll => "shell-agent-approval-full",
        })
    }
}

/// Preference for a new conversation.
#[must_use]
pub fn approval_default() -> ApprovalMode {
    load().ok().flatten().map_or(ApprovalMode::Ask, |config| {
        summary(&config).approval_default
    })
}

/// Live screenshot sharing preference for a conversation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Screenshots {
    /// The model has no screenshot tool.
    #[default]
    Off,
    /// Send a text summary.
    Text,
    /// Include the image in the model request.
    Vision,
}

impl Screenshots {
    /// The available screenshot choices.
    pub const ALL: [Self; 3] = [Self::Off, Self::Text, Self::Vision];

    /// Read the service setting, defaulting to Off.
    #[must_use]
    pub fn read(value: &Value) -> Self {
        match value.as_str() {
            Some("text") => Self::Text,
            Some("vision") => Self::Vision,
            _ => Self::Off,
        }
    }

    /// Stable key in the harness protocol.
    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Text => "text",
            Self::Vision => "vision",
        }
    }

    /// Localized label for the screenshot selector.
    #[must_use]
    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Off => "shell-agent-screenshots-off",
            Self::Text => "shell-agent-screenshots-text",
            Self::Vision => "shell-agent-screenshots-vision",
        })
    }
}

/// One change to the configuration; unknown keys are kept as they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Add an explicitly selected provider from the gateway to the allowlist.
    ApproveProvider(String),
    Provider(String),
    /// Offer an agent account beside the default provider.
    AddAgent(String),
    RemoveAgent(String),
    Model(String),
    AddRoot(String),
    RemoveRoot(String),
    ApprovalDefault(ApprovalMode),
    /// Offer the Assistant a terminal that runs commands as the user.
    TerminalCommands(bool),
    AddSkills(String),
    RemoveSkills(String),
    ServerEnabled(String, bool),
    RemoveServer(String),
    AddServer(String, Server),
}

/// A tool server the user adds. The harness runs a program with the user's
/// own authority, so only an explicit absolute executable is accepted.
#[derive(Clone, PartialEq, Eq)]
pub enum Server {
    Program {
        argv: Vec<String>,
    },
    Web {
        url: String,
        authorization: Option<String>,
    },
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Program { argv } => f
                .debug_struct("Program")
                .field("argv", &argv.len())
                .finish(),
            Self::Web { authorization, .. } => f
                .debug_struct("Web")
                .field("authorization", &authorization.is_some())
                .finish(),
        }
    }
}

/// The harness's server-name rule: 1 to 24 of `a-z`, `0-9` and `_`, starting with a letter.
#[must_use]
pub fn server_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=24).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

fn checked_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    let refuse = || tr("shell-use-an-https-address-or-http-on-127-0-0-1-or-1").to_owned();
    if url.len() > 4096 || url.chars().any(char::is_control) || url.contains(char::is_whitespace) {
        return Err(refuse());
    }
    let (scheme, rest) = url.split_once("://").ok_or_else(refuse)?;
    if rest.contains('#') {
        return Err(tr("shell-the-address-must-not-contain-a-fragment").into());
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(tr("shell-put-credentials-in-the-authorization-field-not-the-address").into());
    }
    let host = match authority.strip_prefix('[') {
        Some(inner) => inner
            .split_once(']')
            .map(|(host, _)| host)
            .ok_or_else(refuse)?,
        None => authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host),
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" => Ok(url.to_owned()),
        "http" if host == "127.0.0.1" || host == "::1" => Ok(url.to_owned()),
        _ => Err(refuse()),
    }
}

fn server_value(server: &Server) -> Result<Value, String> {
    match server {
        Server::Program { argv } => {
            let program = argv
                .first()
                .ok_or_else(|| tr("shell-choose-the-program-to-run"))?;
            if !program.starts_with('/') {
                return Err(tr("shell-use-the-program-s-absolute-path").into());
            }
            if argv.len() > 64
                || argv
                    .iter()
                    .any(|arg| arg.len() > 4096 || arg.contains('\0'))
            {
                return Err(tr("shell-up-to-64-arguments-of-4096-characters").into());
            }
            Ok(json!({"enabled": true, "transport": "stdio", "argv": argv}))
        }
        Server::Web { url, authorization } => {
            let mut value = json!({"enabled": true, "transport": "http", "url": checked_url(url)?});
            if let Some(token) = authorization
                .as_deref()
                .map(str::trim)
                .filter(|token| !token.is_empty())
            {
                if token.len() > 4096 || token.chars().any(|c| (c as u32) < 32 || c == '\u{7f}') {
                    return Err(tr(
                        "shell-the-authorization-must-be-one-line-of-up-to-4096-characters",
                    )
                    .into());
                }
                value["authorization"] = json!(token);
            }
            Ok(value)
        }
    }
}

fn absolute_directory(path: &str) -> Result<String, String> {
    let path = path.trim();
    if !Path::new(path).is_absolute() || path.len() > 4096 || path.contains('\0') {
        return Err(tr("shell-use-an-absolute-folder-path").into());
    }
    let trimmed = path.trim_end_matches('/');
    Ok(if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.to_owned()
    })
}

fn strings<'a>(value: &'a mut Value, key: &str) -> Result<&'a mut Vec<Value>, String> {
    if !value[key].is_array() {
        value[key] = json!([]);
    }
    value[key]
        .as_array_mut()
        .ok_or_else(|| tr("shell-invalid-configuration").to_owned())
}

/// Leaves no provider chosen, so a new chat asks for one. Another service never
/// takes over by itself.
fn choose_none(config: &mut Value) {
    config["default_provider"] = json!("");
    config["enzui"]["model"] = json!("");
}

/// Lists the gateway's providers `names`, and keeps the agent programs, which the
/// gateway doesn't know, and the paired servers, which it reads elsewhere. Returns whether the configuration changed.
pub(crate) fn follow_gateway(config: &mut Value, names: impl Iterator<Item = String>) -> bool {
    let mut providers: Vec<Value> = names.map(Value::from).collect();
    providers.extend(
        config["providers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|id| {
                id.as_str().is_some_and(|id| {
                    crate::agent_accounts::name(id).is_some() || crate::server_link::offers_ai(id)
                })
            })
            .cloned(),
    );
    if config["providers"] == json!(providers) {
        return false;
    }
    if !providers.contains(&config["default_provider"]) {
        choose_none(config);
    }
    config["providers"] = json!(providers);
    true
}

pub fn apply(config: &mut Value, edit: &Edit) -> Result<(), String> {
    match edit {
        Edit::ApproveProvider(name) => {
            if !crate::local_ai::provider_name(name) {
                return Err(tr("shell-that-provider-is-not-approved-in-this-configuration").into());
            }
            let providers = strings(config, "providers")?;
            if !providers
                .iter()
                .any(|provider| provider.as_str() == Some(name))
            {
                providers.push(json!(name));
            }
            return apply(config, &Edit::Provider(name.clone()));
        }
        Edit::AddAgent(name) | Edit::RemoveAgent(name) => {
            if crate::agent_accounts::name(name).is_none() {
                return Err(tr("shell-that-provider-is-not-approved-in-this-configuration").into());
            }
            let providers = strings(config, "providers")?;
            providers.retain(|provider| provider.as_str() != Some(name));
            if matches!(edit, Edit::AddAgent(_)) {
                providers.push(json!(name));
            } else if config["default_provider"].as_str() == Some(name) {
                choose_none(config);
            }
        }
        Edit::Provider(name) => {
            if !config["providers"]
                .as_array()
                .is_some_and(|known| known.iter().any(|p| p.as_str() == Some(name)))
            {
                return Err(tr("shell-that-provider-is-not-approved-in-this-configuration").into());
            }
            if config["default_provider"].as_str().unwrap_or("local") != name {
                config["enzui"]["model"] = json!("");
            }
            config["default_provider"] = json!(name);
        }
        Edit::Model(model) => {
            let model = model.trim();
            if model.len() > 128 || model.chars().any(char::is_control) {
                return Err(tr("shell-model-names-up-to-128-characters").into());
            }
            config["enzui"]["model"] = json!(model);
        }
        Edit::AddRoot(path) | Edit::RemoveRoot(path) => {
            let path = absolute_directory(path)?;
            if !config["profiles"]["default"].is_object() {
                config["profiles"]["default"] = json!({});
            }
            let profile = &mut config["profiles"]["default"];
            let roots = strings(profile, "workspace_roots")?;
            roots.retain(|root| root.as_str() != Some(path.as_str()));
            if matches!(edit, Edit::AddRoot(_)) {
                if roots.len() >= 16 {
                    return Err(tr("shell-up-to-16-workspace-folders").into());
                }
                roots.push(json!(path));
            }
        }
        Edit::ApprovalDefault(mode) => {
            config["enzui"]["approval_default"] = json!(mode.wire());
        }
        Edit::TerminalCommands(on) => {
            if !config["enzui"].is_null() && !config["enzui"].is_object() {
                return Err(tr("shell-invalid-configuration").into());
            }
            config["enzui"]["terminal_commands"] = json!(on);
        }
        Edit::AddSkills(path) | Edit::RemoveSkills(path) => {
            let path = absolute_directory(path)?;
            for key in ["skill_directories", "writable_skill_directories"] {
                let list = strings(config, key)?;
                list.retain(|known| known.as_str() != Some(path.as_str()));
                if matches!(edit, Edit::AddSkills(_)) {
                    list.push(json!(path));
                }
            }
        }
        Edit::ServerEnabled(name, on) => {
            let server = config["mcp_servers"]
                .get_mut(name)
                .filter(|server| server.is_object())
                .ok_or_else(|| tr("shell-that-server-is-no-longer-configured"))?;
            server["enabled"] = json!(on);
        }
        Edit::RemoveServer(name) => {
            config["mcp_servers"]
                .as_object_mut()
                .and_then(|servers| servers.remove(name))
                .ok_or_else(|| tr("shell-that-server-is-no-longer-configured"))?;
        }
        Edit::AddServer(name, server) => {
            if !server_name(name) {
                return Err(tr(
                    "shell-names-are-1-to-24-lowercase-letters-digits-or-starting-with-a-letter",
                )
                .into());
            }
            let value = server_value(server)?;
            if !config["mcp_servers"].is_object() {
                config["mcp_servers"] = json!({});
            }
            let servers = config["mcp_servers"]
                .as_object_mut()
                .ok_or_else(|| tr("shell-invalid-configuration"))?;
            if servers.contains_key(name) {
                return Err(tr("shell-a-server-with-that-name-exists").into());
            }
            if servers.len() >= 8 {
                return Err(tr("shell-up-to-8-tool-servers").into());
            }
            servers.insert(name.clone(), value);
        }
    }
    Ok(())
}

/// What Settings shows of a configuration. Secrets are never read out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub providers: Vec<String>,
    pub provider: String,
    pub model: String,
    pub roots: Vec<String>,
    pub approval_default: ApprovalMode,
    /// The Assistant may run terminal commands as the user.
    pub terminal_commands: bool,
    pub skills: Vec<String>,
    /// Skill folders where Settings may create new skills.
    pub writable_skills: Vec<String>,
    /// Name, enabled, and what it runs or reaches (an executable or URL).
    pub servers: Vec<(String, bool, String)>,
    pub gateway: String,
}

#[must_use]
pub fn summary(config: &Value) -> Summary {
    let texts = |value: &Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let profile = &config["profiles"]["default"];
    let servers = config["mcp_servers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, server)| {
            let target = match server["transport"].as_str() {
                Some("http") => server["url"]
                    .as_str()
                    .unwrap_or("")
                    .split(['?', '#'])
                    .next()
                    .unwrap_or("")
                    .to_owned(),
                _ => server["argv"][0].as_str().unwrap_or("").to_owned(),
            };
            (
                name.clone(),
                server["enabled"].as_bool().unwrap_or(false),
                target,
            )
        })
        .collect();
    Summary {
        providers: texts(&config["providers"]),
        provider: config["default_provider"]
            .as_str()
            .unwrap_or("local")
            .to_owned(),
        model: config["enzui"]["model"].as_str().unwrap_or("").to_owned(),
        roots: texts(&profile["workspace_roots"]),
        approval_default: ApprovalMode::read(&config["enzui"]["approval_default"]),
        terminal_commands: config["enzui"]["terminal_commands"] == true,
        skills: texts(&config["skill_directories"]),
        writable_skills: texts(&config["writable_skill_directories"]),
        servers,
        gateway: config["gateway_socket"].as_str().unwrap_or("").to_owned(),
    }
}

/// Whether the service is running now.
pub async fn running() -> bool {
    crate::bus::bounded(
        tokio::process::Command::new("systemctl")
            .args(["--user", "is-active", "--quiet", UNIT])
            .kill_on_drop(true)
            .status(),
    )
    .await
    .is_some_and(|result| result.is_ok_and(|status| status.success()))
}

fn ensure_config_at(path: &Path, home: &Path, starter: &Value) -> Result<(), String> {
    if load_at(path)?.is_some() {
        return Ok(());
    }
    match save_checked(path, home, starter, None) {
        Ok(()) => Ok(()),
        Err(error) if error == tr("shell-agent-config-changed") && load_at(path)?.is_some() => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

/// Writes the starter configuration when no configuration exists yet, treating
/// a concurrent first write as success.
pub fn ensure_starter_config() -> Result<(), String> {
    let path = config_path().ok_or_else(|| tr("shell-no-home-folder"))?;
    let home = home().ok_or_else(|| tr("shell-no-home-folder"))?;
    ensure_config_at(&path, &home, &starter())
}

/// Has new chats answered by `provider`, creating the configuration if needed.
pub fn use_provider(provider: &str) -> Result<(), String> {
    ensure_starter_config()?;
    let before = load()?;
    let mut config = before.clone().unwrap_or_else(starter);
    apply(&mut config, &Edit::ApproveProvider(provider.to_owned()))?;
    save(&config, before.as_ref())
}

async fn ensure_start_prerequisites() -> Result<(), String> {
    tokio::task::spawn_blocking(|| {
        ensure_starter_config()?;
        crate::local_ai::ensure_gateway_ready()
    })
    .await
    .map_err(|_| tr("shell-the-assistant-service-did-not-start").to_owned())?
}

/// Starts or stops the service for this login only.
pub async fn set_running(on: bool) -> Result<(), String> {
    let marker = stop_marker()?;
    let stopped = marker.exists();
    crate::local_ai::set_marker(&marker, !on).map_err(|error| error.to_string())?;
    let result = if on {
        match ensure_start_prerequisites().await {
            Ok(()) => change_running(true).await,
            Err(error) => Err(error),
        }
    } else {
        change_running(false).await
    };
    if result.is_err() && (!on || !running().await) {
        let _ = crate::local_ai::set_marker(&marker, stopped);
    }
    result
}

/// A Settings stop lasts for this login, even while the panel is polling.
pub async fn start_on_demand() -> Result<(), String> {
    if stop_marker()?.exists() {
        return Err(tr("shell-the-assistant-service-is-not-running").to_owned());
    }
    ensure_start_prerequisites().await?;
    change_running(true).await
}

/// Starts the service if it is not running and waits until it answers.
pub async fn ready() -> Result<(), String> {
    if !running().await {
        start_on_demand().await?;
    }
    for _ in 0..100 {
        if connect().is_ok() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(tr("shell-the-assistant-service-is-not-running").into())
}

async fn change_running(on: bool) -> Result<(), String> {
    let output = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::process::Command::new("systemctl")
            .kill_on_drop(true)
            .args(["--user", if on { "start" } else { "stop" }, UNIT])
            .stdin(std::process::Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| tr("shell-the-assistant-service-did-not-answer"))?
    .map_err(|_| tr("shell-systemctl-is-unavailable"))?;
    if !output.status.success() {
        let base = if on {
            tr("shell-the-assistant-service-did-not-start")
        } else {
            tr("shell-the-assistant-service-did-not-stop")
        };
        let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if detail.is_empty() {
            base.into()
        } else {
            format!("{base}: {detail}")
        });
    }
    if on && !running().await {
        return Err(tr("shell-the-assistant-service-did-not-start").into());
    }
    Ok(())
}

pub(crate) fn private_socket(path: &Path) -> Result<UnixStream, String> {
    let uid = rustix::process::getuid().as_raw();
    let parent = std::fs::metadata(path.parent().ok_or_else(|| tr("shell-invalid-socket"))?)
        .map_err(|_| tr("shell-the-service-is-not-running"))?;
    let socket =
        std::fs::symlink_metadata(path).map_err(|_| tr("shell-the-service-is-not-running"))?;
    use std::os::unix::fs::FileTypeExt;
    if parent.uid() != uid
        || parent.mode() & 0o077 != 0
        || !socket.file_type().is_socket()
        || socket.uid() != uid
        || socket.mode() & 0o077 != 0
    {
        return Err(tr("shell-the-service-socket-is-not-private-to-you").into());
    }
    let stream = UnixStream::connect(path).map_err(|_| tr("shell-the-service-is-not-running"))?;
    let peer = rustix::net::sockopt::socket_peercred(&stream)
        .map_err(|_| tr("shell-the-service-could-not-be-identified"))?;
    if peer.uid.as_raw() != uid {
        return Err(tr("shell-the-service-belongs-to-another-user").into());
    }
    Ok(stream)
}

/// A checked connection to the service, for a turn's event stream.
pub fn connect() -> Result<UnixStream, String> {
    private_socket(&socket_path().ok_or_else(|| tr("shell-no-runtime-folder"))?)
}

/// Localized recovery guidance for actionable turn failures.
pub fn turn_error(code: &str) -> Option<String> {
    if let Some(text) = crate::agent_accounts::error(code) {
        return Some(text);
    }
    if let Some(reason) = code.strip_prefix("provider-refused:") {
        return Some(tr!("shell-assistant-provider-refused", "reason" => reason));
    }
    let key = match code {
        "gateway-unavailable" => "shell-assistant-gateway-unavailable",
        "local-models-unavailable" => "shell-assistant-local-models-unavailable",
        "local-model-missing" => "shell-assistant-local-model-missing",
        "local-model-busy" => "shell-assistant-local-model-busy",
        "local-model-out-of-memory" => "shell-assistant-local-model-out-of-memory",
        "provider-timeout" => "shell-assistant-provider-timeout",
        "online-provider-timeout" => "shell-assistant-online-provider-timeout",
        "provider-not-approved" => "shell-assistant-provider-not-approved",
        "provider-unavailable" => "shell-assistant-provider-unavailable",
        "provider-context-limit" => "shell-assistant-provider-context-limit",
        "request-unavailable" => "shell-assistant-request-unavailable",
        "invalid-attachments" => "shell-assistant-invalid-attachments",
        "screenshot-access-off" => "shell-assistant-screenshot-access-off",
        "screenshot-vision-required" => "shell-assistant-screenshot-vision-required",
        "attachment-vision-required" => "shell-assistant-attachment-vision-required",
        "local-context-limit" => "shell-assistant-local-context-limit",
        "prompt-too-long" => "shell-assistant-prompt-too-long",
        "stale-turn-revision" => "shell-assistant-stale-revision",
        _ => return None,
    };
    Some(tr(key).to_owned())
}

/// The Settings page that resolves a turn failure shown as `text`: the
/// failures whose guidance points at Local AI. A busy model clears on its
/// own, so Try again stays its only action.
#[must_use]
pub fn turn_error_settings(text: &str) -> Option<&'static str> {
    if crate::agent_accounts::needs_account(text) {
        return Some("ai/accounts");
    }
    [
        "shell-assistant-local-models-unavailable",
        "shell-assistant-local-model-missing",
        "shell-assistant-local-model-out-of-memory",
        "shell-assistant-provider-timeout",
        "shell-assistant-provider-not-approved",
        "shell-assistant-provider-unavailable",
    ]
    .into_iter()
    .any(|key| tr(key) == text)
    .then_some("ai/chat")
}

/// The `turn.start` request line, with the skills chosen for this turn as
/// `(name, sha256)`; the harness refuses one that changed since it was listed.
#[must_use]
pub fn turn_request(
    session_id: &str,
    prompt: &str,
    skills: &[(String, String)],
    mode: ApprovalMode,
    screenshots: Screenshots,
) -> Vec<u8> {
    let mut body = json!({"schema_version": 1, "method": "turn.start", "session_id": session_id, "prompt": prompt,
        "approval_mode": mode.wire(), "screenshots": screenshots.wire()});
    if !skills.is_empty() {
        body["skills"] = skills
            .iter()
            .take(MAX_TURN_SKILLS)
            .map(|(name, sha256)| json!({"name": name, "sha256": sha256}))
            .collect();
    }
    let mut raw = serde_json::to_vec(&body).unwrap_or_default();
    raw.push(b'\n');
    raw
}

pub const MAX_TURN_SKILLS: usize = 8;

/// A skill the harness found (`skills.list`): instructions it can add to a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub sha256: String,
}

/// The listed skills; rows of an unknown form are left out.
#[must_use]
pub fn skills(listed: &Value) -> Vec<Skill> {
    listed
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let name = row["name"].as_str().filter(|name| skill_name(name))?;
            let sha256 = row["sha256"]
                .as_str()
                .filter(|sha| sha.len() == 64 && sha.bytes().all(|c| c.is_ascii_hexdigit()))?;
            Some(Skill {
                name: name.to_owned(),
                description: row["description"]
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .take(1024)
                    .collect(),
                sha256: sha256.to_owned(),
            })
        })
        .take(128)
        .collect()
}

/// The harness's skill-name rule: lowercase words of `a-z0-9` joined by `-`, up to 64.
#[must_use]
pub fn skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// Checks a new skill as the harness will, before asking it to write one.
pub fn new_skill(name: &str, description: &str, instructions: &str) -> Result<(), String> {
    if !skill_name(name) {
        return Err(tr("shell-names-are-lowercase-words-of-letters-and-digits-joined-by").into());
    }
    if !(1..=1024).contains(&description.trim().chars().count()) {
        return Err(tr("shell-describe-the-skill-in-up-to-1024-characters").into());
    }
    if instructions.trim().is_empty() || instructions.len() > 60 * 1024 {
        return Err(tr("shell-write-the-instructions-up-to-60-kib").into());
    }
    Ok(())
}

/// One request and its reply on a fresh connection (not for `turn.start`).
pub fn request(method: &str, fields: Value) -> Result<Value, String> {
    let path = socket_path().ok_or_else(|| tr("shell-no-runtime-folder"))?;
    let mut stream = private_socket(&path)?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let mut body = json!({"schema_version": 1, "method": method});
    for (key, value) in fields.as_object().into_iter().flatten() {
        body[key] = value.clone();
    }
    let mut raw = serde_json::to_vec(&body).map_err(|_| tr("shell-invalid-request"))?;
    raw.push(b'\n');
    if raw.len() > MAX_FRAME {
        return Err(tr("shell-the-request-is-too-large").into());
    }
    stream
        .write_all(&raw)
        .map_err(|_| tr("shell-the-service-did-not-accept-the-request"))?;
    let mut line = Vec::new();
    BufReader::new(stream.take(MAX_FRAME as u64 + 1))
        .read_until(b'\n', &mut line)
        .map_err(|_| tr("shell-the-service-did-not-answer"))?;
    if line.len() > MAX_FRAME || !line.ends_with(b"\n") {
        return Err(tr("shell-the-service-answered-in-an-unknown-form").into());
    }
    let reply: Value = serde_json::from_slice(&line)
        .map_err(|_| tr("shell-the-service-answered-in-an-unknown-form"))?;
    match reply["ok"].as_bool() {
        Some(true) => Ok(reply["result"].clone()),
        _ => Err(reply["error"].as_str().map_or_else(|| tr("shell-the-service-refused-the-request").to_owned(), |error| crate::agent_accounts::error(error).unwrap_or_else(|| tr!("shell-the-service-refused", "arg0" => error.chars().take(160).collect::<String>())))),
    }
}

fn gateway_get(gateway: &str, route: &str) -> Result<Value, String> {
    let path = Path::new(gateway);
    if !path.is_absolute() {
        return Err(tr("shell-no-gateway-is-configured").into());
    }
    let mut stream =
        private_socket(path).map_err(|_| tr("shell-the-ai-gateway-is-not-running").to_owned())?;
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    let request = format!("GET {route} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|_| tr("shell-the-ai-gateway-did-not-answer"))?;
    let mut response = Vec::new();
    stream
        .take(MAX_FRAME as u64)
        .read_to_end(&mut response)
        .map_err(|_| tr("shell-the-ai-gateway-did-not-answer"))?;
    let text = String::from_utf8_lossy(&response);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| tr("shell-the-ai-gateway-answered-in-an-unknown-form"))?;
    if head.split(' ').nth(1) != Some("200")
        || head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked")
    {
        return Err(tr("shell-the-ai-gateway-did-not-list-its-models").into());
    }
    serde_json::from_str(body.trim())
        .map_err(|_| tr("shell-the-ai-gateway-answered-in-an-unknown-form").into())
}

/// Lists enabled chat providers the harness is configured to accept.
pub fn chat_providers(setup: &Summary) -> Result<Vec<(String, String)>, String> {
    let result = gateway_get(&setup.gateway, "/v1/providers")?;
    Ok(result["providers"]
        .as_array()
        .ok_or_else(|| tr("shell-the-ai-gateway-answered-in-an-unknown-form").to_owned())?
        .iter()
        .filter_map(|provider| {
            let id = provider["id"].as_str()?;
            let kind = provider["kind"].as_str()?;
            let enabled = provider["enabled"].as_bool().unwrap_or(kind == "local");
            let chat = matches!(kind, "local" | "chatgpt-login")
                || provider["capabilities"]
                    .as_array()
                    .is_some_and(|caps| caps.iter().any(|cap| cap == "chat"));
            (enabled && chat && setup.providers.iter().any(|allowed| allowed == id))
                .then(|| (id.to_owned(), kind.to_owned()))
        })
        .collect())
}

/// None means a confirmed logout. A locked keyring or a failed request is
/// inconclusive. The opaque sign-in ID changes on login, not token rotation.
pub fn plan_identity(gateway: &str) -> Result<Option<String>, String> {
    let status = gateway_get(gateway, "/v1/accounts/chatgpt")?;
    match status["signed_in"].as_bool() {
        Some(true) => Ok(Some(
            status["catalogue_id"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )),
        Some(false)
            if status["account_known"] == true
                || (status["account_known"].is_null() && status["error"].is_null()) =>
        {
            Ok(None)
        }
        _ => Err(tr("shell-the-ai-gateway-did-not-list-its-models").into()),
    }
}

/// Lists the chat models offered by a gateway provider.
pub fn models(gateway: &str, provider: &str) -> Result<Vec<String>, String> {
    Ok(model_catalogue(gateway, provider)?
        .into_iter()
        .map(|m| m.id)
        .collect())
}

/// Only expose levels explicitly advertised by this model. Compatible APIs
/// commonly return IDs alone, which must not imply reasoning support.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatModel {
    pub id: String,
    pub name: Option<String>,
    /// What the provider says the model is for.
    pub description: Option<String>,
    pub default: bool,
    pub levels: Vec<String>,
    pub default_level: Option<String>,
}

impl ChatModel {
    fn parse(model: &Value) -> Option<Self> {
        let id = model["id"].as_str()?;
        if model["kind"] == "speech"
            || !(1..=128).contains(&id.chars().count())
            || id.chars().any(char::is_control)
        {
            return None;
        }
        let mut levels = Vec::new();
        for entry in model["supported_reasoning_levels"]
            .as_array()
            .into_iter()
            .flatten()
        {
            if let Some(level) = entry.as_str().or_else(|| entry["effort"].as_str())
                && (1..=32).contains(&level.len())
                && level.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                && !levels.iter().any(|v| v == level)
            {
                levels.push(level.to_owned());
            }
        }
        let default_level = model["default_reasoning_level"]
            .as_str()
            .filter(|v| levels.iter().any(|l| l == v))
            .map(str::to_owned);
        let text = |value: &Value| {
            value
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
                .map(str::to_owned)
        };
        Some(Self {
            id: id.to_owned(),
            name: text(&model["display_name"]).or_else(|| text(&model["name"])),
            description: text(&model["description"]),
            default: model["default"] == true,
            levels,
            default_level,
        })
    }
}

pub fn model_catalogue(gateway: &str, provider: &str) -> Result<Vec<ChatModel>, String> {
    use std::fmt::Write as _;
    if crate::agent_accounts::name(provider).is_some() {
        let listed = request("agents.models", json!({"agent": provider}))?;
        let mut models: Vec<_> = listed["models"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(ChatModel::parse)
            .collect();
        models.sort_by_key(|model| !model.default);
        return Ok(models);
    }
    let mut query = String::new();
    for byte in provider.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            query.push(char::from(byte));
        } else {
            let _ = write!(query, "%{byte:02X}");
        }
    }
    let value = gateway_get(gateway, &format!("/v1/models?provider={query}"))?;
    let rows = value["data"]
        .as_array()
        .ok_or_else(|| tr("shell-the-ai-gateway-answered-in-an-unknown-form").to_owned())?;
    Ok(rows.iter().filter_map(ChatModel::parse).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_online_account_keeps_the_programs_and_never_picks_another_ai() {
        let mut config = starter();
        config["providers"] = json!(["local", "openai", "agent-codex"]);
        config["default_provider"] = json!("agent-codex");
        config["enzui"]["model"] = json!("model-a");
        let names = |names: &[&str]| names.iter().map(ToString::to_string).collect::<Vec<_>>();

        assert!(follow_gateway(
            &mut config,
            names(&["groq", "local", "openai"]).into_iter()
        ));
        assert_eq!(
            config["providers"],
            json!(["groq", "local", "openai", "agent-codex"])
        );
        assert_eq!(config["default_provider"], "agent-codex");
        assert_eq!(config["enzui"]["model"], "model-a");

        apply(&mut config, &Edit::Provider("openai".into())).unwrap();
        config["enzui"]["model"] = json!("model-b");
        assert!(follow_gateway(
            &mut config,
            names(&["groq", "local"]).into_iter()
        ));
        assert_eq!(config["default_provider"], "");
        assert_eq!(config["enzui"]["model"], "");
    }

    #[test]
    fn concurrent_ensure_config_at_treats_racing_first_write_as_success() {
        let home = tempfile::tempdir().unwrap();
        let config_path = home.path().join(".config/enzimos/agent-harness.json");
        let skills = home.path().join(".config/enzimos/skills");
        let config = json!({
            "gateway_socket": "/run/user/1000/enzimos-ai-gateway/service.sock",
            "providers": ["local"],
            "default_provider": "local",
            "profiles": {"default": {"workspace_roots": []}},
            "skill_directories": [skills.to_string_lossy()],
            "writable_skill_directories": [skills.to_string_lossy()],
            "mcp_servers": {}
        });
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(16));
        let handles: Vec<_> = (0..16)
            .map(|_| {
                let path = config_path.clone();
                let home_path = home.path().to_path_buf();
                let starter = config.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    barrier.wait();
                    ensure_config_at(&path, &home_path, &starter)
                })
            })
            .collect();
        for handle in handles {
            assert_eq!(handle.join().unwrap(), Ok(()));
        }
        assert!(load_at(&config_path).unwrap().is_some());
    }

    #[test]
    fn effort_requires_valid_advertised_levels() {
        let plain = ChatModel::parse(&json!({"id":"gpt-5"})).unwrap();
        assert!(plain.levels.is_empty());
        let m=ChatModel::parse(&json!({"id":"m","supported_reasoning_levels":["low",{"effort":"high"},"low","bad level"],"default_reasoning_level":"medium"})).unwrap();
        assert_eq!(m.levels, ["low", "high"]);
        assert!(m.default_level.is_none());
        assert!(ChatModel::parse(&json!({"kind":"speech","id":"asr"})).is_none());
    }

    #[tokio::test]
    async fn manual_stop_blocks_panel_restarts() {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink("/usr/bin/true", dir.path().join("systemctl")).unwrap();
        if std::env::var_os("ENZIM_STOP_TEST").is_none() {
            assert!(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .env("ENZIM_STOP_TEST", "1")
                    .env("PATH", dir.path())
                    .env("XDG_RUNTIME_DIR", dir.path())
                    .arg("manual_stop_blocks_panel_restarts")
                    .status()
                    .unwrap()
                    .success()
            );
            return;
        }
        set_running(false).await.unwrap();
        assert!(start_on_demand().await.is_err());
        set_running(true).await.unwrap();
        start_on_demand().await.unwrap();
    }

    #[test]
    fn agent_harness_behaviour() {
        {
            let mut config = starter();
            config["future"] = json!({"kept": true});
            config["mcp_servers"]["docs"] = json!({"enabled": true, "transport": "http", "url": "https://example.org/mcp?token=x", "authorization": "Bearer secret"});
            apply(&mut config, &Edit::AddRoot("/home/ann/Projects/".into())).unwrap();
            apply(
                &mut config,
                &Edit::ApprovalDefault(ApprovalMode::WorkspaceEdits),
            )
            .unwrap();
            apply(&mut config, &Edit::Model("qwen3".into())).unwrap();
            apply(&mut config, &Edit::ServerEnabled("docs".into(), false)).unwrap();
            assert!(
                apply(&mut config, &Edit::Provider("cloud".into())).is_err(),
                "only approved providers"
            );
            assert!(apply(&mut config, &Edit::AddRoot("relative".into())).is_err());
            let shown = summary(&config);
            assert_eq!(shown.roots, ["/home/ann/Projects"]);
            assert_eq!(shown.approval_default, ApprovalMode::WorkspaceEdits);
            assert_eq!(shown.model, "qwen3");
            assert_eq!(
                shown.servers,
                [(
                    "docs".to_owned(),
                    false,
                    "https://example.org/mcp".to_owned()
                )]
            );
            assert_eq!(config["future"]["kept"], json!(true));
            assert_eq!(
                config["mcp_servers"]["docs"]["authorization"],
                json!("Bearer secret"),
                "kept, not shown"
            );
            apply(&mut config, &Edit::RemoveServer("docs".into())).unwrap();
            assert!(summary(&config).servers.is_empty());
        }
        {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("config/harness.json");
            let mut config = json!({"skill_directories":[], "preserved":true});
            save_at(&path, directory.path(), &config).unwrap();
            let original = std::fs::read(&path).unwrap();
            assert_eq!(std::fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
            let blocked = directory.path().join("blocked");
            std::fs::write(&blocked, b"not a directory").unwrap();
            config["skill_directories"] = json!([blocked.join("skills")]);
            assert!(save_at(&path, directory.path(), &config).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), original);
            let outside = tempfile::tempdir().unwrap();
            let link = directory.path().join("outside");
            std::os::unix::fs::symlink(outside.path(), &link).unwrap();
            config["skill_directories"] = json!([link.join("new-skills")]);
            assert!(save_at(&path, directory.path(), &config).is_err());
            assert!(!outside.path().join("new-skills").exists());
            assert_eq!(std::fs::read(&path).unwrap(), original);
            config["skill_directories"] = json!([directory.path().join("skills/nested")]);
            save_at(&path, directory.path(), &config).unwrap();
            assert!(directory.path().join("skills/nested").is_dir());
        }
        {
            let mut config = starter();
            let web = |url: &str| Server::Web {
                url: url.into(),
                authorization: Some("Bearer secret".into()),
            };
            apply(
                &mut config,
                &Edit::AddServer("docs".into(), web("https://example.org/mcp")),
            )
            .unwrap();
            assert_eq!(
                config["mcp_servers"]["docs"],
                json!({"enabled": true, "transport": "http", "url": "https://example.org/mcp", "authorization": "Bearer secret"})
            );
            apply(
                &mut config,
                &Edit::AddServer("local_1".into(), web("http://127.0.0.1:8080/mcp")),
            )
            .unwrap();
            apply(
                &mut config,
                &Edit::AddServer("v6".into(), web("http://[::1]:9/")),
            )
            .unwrap();
            for url in [
                "http://example.org/mcp",
                "http://localhost/mcp",
                "https://user:pw@example.org/",
                "https://example.org/#x",
                "ftp://example.org",
                "https://exa mple.org",
            ] {
                assert!(
                    apply(&mut config, &Edit::AddServer("other".into(), web(url))).is_err(),
                    "{url}"
                );
            }
            assert!(
                apply(
                    &mut config,
                    &Edit::AddServer("docs".into(), web("https://example.org/b"))
                )
                .is_err(),
                "names stay unique"
            );
            for name in ["", "Docs", "1docs", "docs-x", "abcdefghijklmnopqrstuvwxy"] {
                assert!(
                    apply(
                        &mut config,
                        &Edit::AddServer(name.into(), web("https://example.org/"))
                    )
                    .is_err(),
                    "{name}"
                );
            }
            let program = |argv: &[&str]| Server::Program {
                argv: argv.iter().map(|a| (*a).to_owned()).collect(),
            };
            assert!(
                apply(
                    &mut config,
                    &Edit::AddServer("relative".into(), program(&["enzui-mcp"]))
                )
                .is_err()
            );
            assert!(apply(&mut config, &Edit::AddServer("empty".into(), program(&[]))).is_err());
            apply(
                &mut config,
                &Edit::AddServer(
                    "center".into(),
                    program(&[
                        "/usr/bin/enzui-mcp",
                        "--socket",
                        "/run/user/1000/enzui/center.sock",
                    ]),
                ),
            )
            .unwrap();
            assert_eq!(
                config["mcp_servers"]["center"]["argv"][2],
                json!("/run/user/1000/enzui/center.sock")
            );
            assert!(
                !format!(
                    "{:?}",
                    Edit::AddServer("docs".into(), web("https://example.org/?token=x"))
                )
                .contains("secret")
            );
            assert!(
                !format!(
                    "{:?}",
                    Edit::AddServer("docs".into(), web("https://example.org/?token=x"))
                )
                .contains("token=x")
            );
            for name in ["a", "b", "c", "d"] {
                apply(
                    &mut config,
                    &Edit::AddServer(name.into(), web("https://example.org/")),
                )
                .unwrap();
            }
            assert!(
                apply(
                    &mut config,
                    &Edit::AddServer("ninth".into(), web("https://example.org/"))
                )
                .is_err(),
                "harness limit of 8"
            );
        }
        {
            let sha = "a".repeat(64);
            let chosen: Vec<_> = (0..10)
                .map(|i| (format!("skill-{i}"), sha.clone()))
                .collect();
            let line = turn_request(
                "s1",
                "hello",
                &chosen,
                ApprovalMode::AllowAll,
                Screenshots::Vision,
            );
            let body: Value = serde_json::from_slice(&line[..line.len() - 1]).unwrap();
            assert_eq!(body["approval_mode"], "full_send");
            // Settings saved under the earlier Full send name still read as Allow all.
            assert_eq!(
                ApprovalMode::read(&json!("full_send")),
                ApprovalMode::AllowAll
            );
            assert_eq!(
                ApprovalMode::read(&json!("allow_all")),
                ApprovalMode::AllowAll
            );
            assert_eq!(body["screenshots"], "vision");
            assert_eq!(body["skills"].as_array().unwrap().len(), MAX_TURN_SKILLS);
            assert_eq!(body["skills"][0], json!({"name": "skill-0", "sha256": sha}));
            let plain = turn_request("s1", "hello", &[], ApprovalMode::Ask, Screenshots::Off);
            let plain: Value = serde_json::from_slice(&plain).unwrap();
            assert!(plain.get("skills").is_none(), "no field without a choice");
            let listed = json!([
                {"name": "release-notes", "description": "Notes", "sha256": sha},
                {"name": "Bad", "description": "x", "sha256": sha},
                {"name": "short-sha", "description": "x", "sha256": "abc"},
            ]);
            assert_eq!(
                skills(&listed),
                [Skill {
                    name: "release-notes".into(),
                    description: "Notes".into(),
                    sha256: sha
                }]
            );
            assert!(new_skill("release-notes", "Summarize", "Use bullets").is_ok());
            assert!(new_skill("release_notes", "Summarize", "x").is_err());
            assert!(new_skill("notes", "", "x").is_err());
            assert!(new_skill("notes", "d", "  ").is_err());
        }
    }
}
