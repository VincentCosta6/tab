use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{AgentKind, UserProfile};
use crate::ranker::RankingRules;

/// User configuration, persisted as JSON in the app config dir. Connection
/// secrets are carried here in memory but saved in the vault
/// ([`crate::secrets`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TabConfig {
    #[serde(default)]
    pub profile: UserProfile,
    #[serde(default)]
    pub ranking: RankingConfig,
    /// Keyed by connector id. Settings are free-form so new connectors need
    /// no config changes; each connector declares its fields in its descriptor.
    #[serde(default = "default_connectors")]
    pub connectors: BTreeMap<String, ConnectorConfig>,
    #[serde(default)]
    pub agent: AgentConfig,
    #[serde(default)]
    pub mcp: McpConfig,
    /// Remote MCP servers the person connected, by id (the server name
    /// agents see). Their sign-ins live in the vault, not here.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_servers: BTreeMap<String, crate::remote_mcp::RemoteMcpConfig>,
    #[serde(default)]
    pub storage: StorageConfig,
    /// What agents, language servers and workflow commands may touch.
    #[serde(default)]
    pub sandbox: crate::sandbox::SandboxConfig,
    /// Where this person's hub runs.
    #[serde(default)]
    pub hub: HubConfig,
    /// The in-app browser.
    #[serde(default)]
    pub browser: BrowserConfig,
    /// Set once the first-launch onboarding is finished.
    #[serde(default)]
    pub onboarded: bool,
}

/// The in-app browser.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BrowserConfig {
    /// Whether it may copy logins (cookies) from the person's other browsers
    /// ([`crate::browser_cookies`]). Off until they turn it on; `None` until
    /// they've been asked, which the browser does once.
    #[serde(default)]
    pub import_logins: Option<bool>,
    /// What agents may do with the browser ([`crate::browser_agent`]). Off
    /// until the person turns it on.
    #[serde(default)]
    pub agents: crate::browser_agent::AgentBrowsing,
    /// Ports on this computer agents may open (the person's dev servers).
    #[serde(default)]
    pub agent_dev_ports: Vec<u16>,
    /// Turns off the second check on plans and near-matches
    /// ([`crate::browser_agent::critic`]); on unless the person turns it off.
    #[serde(default)]
    pub agent_critic_off: bool,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatView {
    #[default]
    Results,
    Transcript,
}

/// Which coding agent tab drives, and how.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentConfig {
    /// `None` until onboarding picks one.
    #[serde(default)]
    pub kind: Option<AgentKind>,
    /// Override for `kind`'s executable, from before each harness kept its
    /// own (`commands`). Read through [`AgentConfig::command_for`].
    #[serde(default)]
    pub command: Option<String>,
    /// Override for each harness's executable (`claude`, `agy`, or a
    /// full path), by harness. Missing finds it on PATH.
    #[serde(default)]
    pub commands: BTreeMap<String, String>,
    /// The model for `kind`'s chats, e.g. `sonnet` for Claude Code,
    /// `anthropic/claude-sonnet-5-5` for OpenCode. Kept in step with
    /// `models[kind]`; read through [`AgentConfig::model_for`].
    #[serde(default)]
    pub model: Option<String>,
    /// The model each harness's chats use, by harness (`claude_code`,
    /// `opencode`). A chat stays on the harness it started on, so each keeps
    /// its own. Missing means the harness's own default.
    #[serde(default)]
    pub models: BTreeMap<String, String>,
    /// Folder sessions start in. Defaults to the home folder.
    #[serde(default)]
    pub workdir: Option<String>,
    /// Claude Code permission mode. Tool approvals that need a person are
    /// routed to tab's chat either way.
    #[serde(default = "default_permission_mode")]
    pub permission_mode: String,
    /// Claude Code's reasoning effort (`low`, `medium`, `high`, `xhigh`,
    /// `max`). Empty uses the person's own Claude Code setting, or Claude
    /// Code's default when they have none.
    #[serde(default)]
    pub effort: String,
    #[serde(default)]
    pub budget: BudgetConfig,
    /// Default presentation of agent turns. The transcript stays intact.
    #[serde(default)]
    pub chat_view: ChatView,
    #[serde(default = "default_true")]
    pub brief_replies: bool,
    /// Offer a likely next reply after each turn (Tab fills it, Enter sends).
    #[serde(default = "default_true")]
    pub suggest_replies: bool,
    /// When a chat task is marked done, a small model asks whether it could
    /// have been a workflow and, if so, leaves the idea on the task.
    #[serde(default = "default_true")]
    pub workflow_ideas: bool,
    /// Names chats started in tab with a small model as the work comes into focus.
    #[serde(default)]
    pub titler: TitlerConfig,
    /// Strict mode: chats load only tab's own MCP server (every tool comes
    /// through a connection), never the person's personal agent setup: their
    /// MCP servers and claude.ai connectors, user settings, hooks and
    /// plugins. The repo's own config still loads, and tab carries over the
    /// few personal choices that decide how well the agent works rather than
    /// what it can reach: model, effort, thinking and (in chats on their own
    /// work) their `CLAUDE.md`. On by default; review chats are always strict.
    #[serde(default = "default_true")]
    pub strict: bool,
    /// Harnesses (`opencode`) whose chats run through the Agent Client
    /// Protocol instead of their own adapter. A preview, per harness, until
    /// the chats match (see `agents::acp`).
    #[serde(default)]
    pub acp: Vec<String>,
    /// Automatically watch new PRs in task Context, independent of individual watches.
    #[serde(default)]
    pub autofix: bool,
}

/// The titler: after the first few turns of a chat, a small model renames
/// its task so the queue says what the thread is actually doing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TitlerConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// The harness it runs on, any one installed. `None` is the one chats use.
    #[serde(default)]
    pub agent: Option<AgentKind>,
    /// Claude Code model alias or id. Empty means `claude-haiku-5-5`.
    /// OpenCode uses its own configured model.
    #[serde(default)]
    pub model: Option<String>,
    /// The person's own rules, added after the default ones, e.g.
    /// "Start with the repo name" or "Use ticket ids when there is one".
    #[serde(default)]
    pub instructions: String,
}

impl Default for TitlerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            agent: None,
            model: None,
            instructions: String::new(),
        }
    }
}

/// Spend limits for agents and the ranker. Costs are what the agent reports:
/// real spend on an API key, the API-equivalent figure on a Claude plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BudgetConfig {
    /// New agent turns are refused once today's spend reaches this.
    #[serde(default)]
    pub daily_usd: Option<f64>,
    #[serde(default)]
    pub monthly_usd: Option<f64>,
    /// Claude Code stops a single turn past this (`--max-budget-usd`).
    #[serde(default)]
    pub per_turn_usd: Option<f64>,
    /// On a Claude plan, background queue reading pauses once any usage
    /// window passes this fraction, keeping the rest for your own work.
    #[serde(default = "default_ranker_plan_cap")]
    pub ranker_plan_cap: f64,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self {
            daily_usd: None,
            monthly_usd: None,
            per_turn_usd: None,
            ranker_plan_cap: default_ranker_plan_cap(),
        }
    }
}

fn default_ranker_plan_cap() -> f64 {
    0.8
}

impl BudgetConfig {
    /// Why a new turn can't start, if a limit is reached.
    pub fn blocked(&self, s: &crate::store::UsageSummary) -> Option<String> {
        if let Some(d) = self.daily_usd.filter(|d| *d > 0.0 && s.today_usd >= *d) {
            return Some(format!(
                "Today's agent budget of ${d:.2} is used up (${:.2} spent). Raise it in Settings → Agent.",
                s.today_usd
            ));
        }
        if let Some(m) = self.monthly_usd.filter(|m| *m > 0.0 && s.month_usd >= *m) {
            return Some(format!(
                "This month's agent budget of ${m:.2} is used up (${:.2} spent). Raise it in Settings → Agent.",
                s.month_usd
            ));
        }
        None
    }
}

/// Why `path` can't be a folder sessions start in, or `None` when it can.
pub fn folder_problem(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    if path.starts_with('~') {
        return Some(format!(
            "{path} starts with ~, which tab doesn't expand. Use the full path."
        ));
    }
    let p = Path::new(path);
    if p.is_dir() {
        None
    } else if p.exists() {
        Some(format!("{path} is a file, not a folder."))
    } else {
        Some(format!("{path} doesn't exist."))
    }
}

impl AgentConfig {
    /// Why the work folder can't be used, or `None` when it can (or isn't set).
    pub fn workdir_problem(&self) -> Option<String> {
        self.workdir.as_deref().and_then(folder_problem)
    }

    /// The model `kind`'s chats run on, `None` for the harness's default.
    pub fn model_for(&self, kind: AgentKind) -> Option<&str> {
        let own = self.models.get(kind.as_str()).map(String::as_str);
        let legacy = (self.kind == Some(kind))
            .then_some(self.model.as_deref())
            .flatten();
        own.or(legacy).map(str::trim).filter(|m| !m.is_empty())
    }

    /// The executable set for `kind`, `None` to find it on PATH.
    pub fn command_for(&self, kind: AgentKind) -> Option<&str> {
        let own = self.commands.get(kind.as_str()).map(String::as_str);
        let legacy = (self.kind == Some(kind))
            .then_some(self.command.as_deref())
            .flatten();
        own.or(legacy).map(str::trim).filter(|c| !c.is_empty())
    }

    /// Sets `kind`'s model (`None` for its default), keeping `model` in step
    /// when `kind` is the harness new chats use.
    pub fn set_model(&mut self, kind: AgentKind, model: Option<String>) {
        let model = model
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty());
        match &model {
            Some(m) => self.models.insert(kind.as_str().into(), m.clone()),
            None => self.models.remove(kind.as_str()),
        };
        if self.kind == Some(kind) {
            self.model = model;
        }
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            kind: None,
            command: None,
            commands: BTreeMap::new(),
            model: None,
            models: BTreeMap::new(),
            workdir: None,
            permission_mode: default_permission_mode(),
            effort: String::new(),
            budget: BudgetConfig::default(),
            chat_view: ChatView::default(),
            brief_replies: true,
            suggest_replies: true,
            workflow_ideas: true,
            titler: TitlerConfig::default(),
            strict: true,
            acp: Vec::new(),
            autofix: false,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_permission_mode() -> String {
    "auto".into()
}

/// tab's local MCP server, which agents use to search the queue and add context.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpConfig {
    #[serde(default = "default_mcp_port")]
    pub port: u16,
    /// Bearer token agents must send. Generated on first launch.
    #[serde(default)]
    pub token: String,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            port: default_mcp_port(),
            token: String::new(),
        }
    }
}

fn default_mcp_port() -> u16 {
    47821
}

/// How long tab keeps chat attachments and review checkouts, and how much
/// space they may take.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StorageConfig {
    /// Attachments of chats idle this long, and review checkouts unopened
    /// this long, are removed.
    #[serde(default = "default_keep_days")]
    pub keep_days: u32,
    /// Past this many GB, the least recently used attachments and checkouts
    /// are removed until it fits. `None` for no limit.
    #[serde(default = "default_max_gb")]
    pub max_gb: Option<f64>,
}

fn default_keep_days() -> u32 {
    7
}

fn default_max_gb() -> Option<f64> {
    Some(5.0)
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            keep_days: default_keep_days(),
            max_gb: default_max_gb(),
        }
    }
}

impl StorageConfig {
    /// How long unused things are kept; at least a day.
    pub fn keep(&self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.keep_days.max(1)) * 86_400)
    }

    /// The size limit in bytes, if any.
    pub fn max_bytes(&self) -> Option<u64> {
        self.max_gb
            .filter(|g| g.is_finite() && *g > 0.0)
            .map(|g| (g * 1024.0 * 1024.0 * 1024.0) as u64)
    }
}

impl Default for TabConfig {
    fn default() -> Self {
        Self {
            profile: UserProfile::default(),
            ranking: RankingConfig::default(),
            connectors: default_connectors(),
            agent: AgentConfig::default(),
            mcp: McpConfig::default(),
            mcp_servers: Default::default(),
            storage: StorageConfig::default(),
            sandbox: Default::default(),
            hub: HubConfig::default(),
            browser: BrowserConfig::default(),
            onboarded: false,
        }
    }
}

/// Where the hub that syncs this person's work runs.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HubConfig {
    #[serde(default)]
    pub mode: HubMode,
    /// The cloud hub this computer's work moved into, by id. Set by the
    /// move; while set (and `mode` is cloud), `tab.db` syncs with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud_hub: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HubMode {
    /// tab's cloud hub, reached by signing in to a tab account. Work
    /// syncs with it once this computer has moved there (`cloud_hub`);
    /// until then it stays in the app's own hub.
    Cloud,
    /// The hub inside the desktop app, on this computer only. Installs from
    /// before the choice existed stay here.
    #[default]
    Local,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RankingConfig {
    #[serde(default)]
    pub rules: RankingRules,
    #[serde(default)]
    pub ai: AiConfig,
    /// A decision model (Jev, Luna) in place of Claude Haiku for the AI
    /// layer. Off until a provider is picked.
    #[serde(default)]
    pub decision: DecisionConfig,
}

/// Which decision model ranks the queue. See `tab_core::decisions`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DecisionConfig {
    /// A provider from the decision catalog (`openrouter`, `typesafe`,
    /// `openai`). Empty means the AI layer uses Claude Haiku.
    #[serde(default)]
    pub provider: String,
    /// One of the provider's models; empty means its first.
    #[serde(default)]
    pub model: Option<String>,
    /// Keys by provider id. A provider's environment variable fills in a
    /// missing one.
    #[serde(default)]
    pub api_keys: std::collections::BTreeMap<String, String>,
    /// Reuse the key a harness already has, by provider id
    /// (`{"openrouter": "opencode"}`). Set only when the person says yes.
    #[serde(default)]
    pub key_from: std::collections::BTreeMap<String, String>,
    /// Another address for the provider (a proxy, or a test server).
    #[serde(default)]
    pub base_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AiConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Where the ranker's Haiku calls go. `auto` uses the API key when there
    /// is one, otherwise your Claude plan through the Claude Code CLI.
    #[serde(default)]
    pub backend: AiBackend,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    /// The person's own words about what matters, e.g. "Anything from my
    /// manager is urgent. Dependabot PRs can wait until Friday."
    #[serde(default)]
    pub instructions: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AiBackend {
    #[default]
    Auto,
    Api,
    ClaudeCode,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            backend: AiBackend::Auto,
            api_key: None,
            model: None,
            instructions: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ConnectorConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Where it runs: on this computer (its sign-in never leaves it), or in
    /// tab cloud, which keeps it running while every computer is off.
    #[serde(default, skip_serializing_if = "is_this_computer")]
    pub runs_on: tab_domain::runner::RunsOn,
}

fn is_this_computer(r: &tab_domain::runner::RunsOn) -> bool {
    *r == tab_domain::runner::RunsOn::ThisComputer
}

impl ConnectorConfig {
    pub fn on() -> Self {
        Self {
            enabled: true,
            settings: Default::default(),
            runs_on: Default::default(),
        }
    }

    /// Whether this computer runs it (rather than tab cloud).
    pub fn runs_here(&self) -> bool {
        self.enabled && self.runs_on == tab_domain::runner::RunsOn::ThisComputer
    }
    /// A required setting this connection does without because it signed
    /// in another way: email's password, when it signed in with Google or
    /// Microsoft ([`crate::mail_oauth`]).
    pub fn covered_by_sign_in(&self, key: &str) -> bool {
        key == "password" && self.str("auth").is_some()
    }

    pub fn str(&self, key: &str) -> Option<&str> {
        self.settings.get(key)?.as_str().filter(|s| !s.is_empty())
    }
    pub fn u64(&self, key: &str) -> Option<u64> {
        let v = self.settings.get(key)?;
        v.as_u64().or_else(|| v.as_str()?.parse().ok())
    }
}

fn yes() -> bool {
    true
}

/// Writes through a temporary file, so a crash mid-write doesn't leave a
/// half-written config, readable only by this user on Unix.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("json.tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&tmp)?.write_all(bytes)?;
    std::fs::rename(&tmp, path)
}

fn default_connectors() -> BTreeMap<String, ConnectorConfig> {
    // tab's own task connector is always on.
    // Sample data is opt-in from onboarding, never on behind its back.
    BTreeMap::from([("tab".to_string(), ConnectorConfig::on())])
}

impl TabConfig {
    /// Reads `config.json` and the connection secrets kept in the vault
    /// ([`crate::secrets`]). Secrets an older version wrote into the file
    /// move into the vault here.
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let mut cfg: TabConfig = match std::fs::read_to_string(path) {
            Ok(s) => serde_json::from_str(&s)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => TabConfig::default(),
            Err(e) => return Err(e.into()),
        };
        let plaintext = crate::secrets::has_plaintext(&cfg);
        match crate::secrets::read(&crate::secrets::vault_for(path)) {
            Ok(stored) => {
                crate::secrets::merge(&mut cfg, stored);
                if plaintext {
                    match cfg.save(path) {
                        Ok(()) => tracing::info!("moved connection secrets into the vault"),
                        Err(e) => {
                            tracing::warn!(error = %e, "couldn't move secrets into the vault")
                        }
                    }
                }
            }
            Err(e) => {
                // Saving now would drop what's in the vault, so this run
                // keeps secrets in the file, as older versions did.
                tracing::warn!(error = %e, "couldn't read connection secrets from the vault");
                crate::secrets::keep_in_file(path);
            }
        }
        cfg.apply_env();
        cfg.ranking.rules.upgrade();
        // Older configs kept one model, for the harness in use.
        if let (Some(kind), Some(m)) = (cfg.agent.kind, cfg.agent.model.clone()) {
            cfg.agent.models.entry(kind.as_str().into()).or_insert(m);
        }
        // And one command, for the same harness.
        if let (Some(kind), Some(c)) = (cfg.agent.kind, cfg.agent.command.take()) {
            cfg.agent.commands.entry(kind.as_str().into()).or_insert(c);
        }
        // Always enabled, but keep its saved settings (search by meaning, etc.).
        cfg.connectors
            .entry("tab".into())
            .or_insert_with(ConnectorConfig::on)
            .enabled = true;
        if cfg.mcp.token.is_empty() {
            cfg.mcp.token = uuid::Uuid::new_v4().simple().to_string();
            // Persist it so agent configs written earlier stay valid.
            let _ = cfg.save(path);
        }
        Ok(cfg)
    }

    /// Writes `config.json` without secrets; they go to the vault. If the
    /// vault can't be written (or read at launch), they stay in the file
    /// rather than being lost.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = if crate::secrets::kept_in_file(path) {
            self.clone()
        } else {
            let (file, stored) = crate::secrets::split(self);
            match crate::secrets::write(&crate::secrets::vault_for(path), &stored) {
                Ok(()) => file,
                Err(e) => {
                    tracing::warn!(error = %e, "couldn't write connection secrets to the vault");
                    self.clone()
                }
            }
        };
        write_private(path, serde_json::to_string_pretty(&file)?.as_bytes())?;
        Ok(())
    }

    pub fn connector(&self, id: &str) -> Option<&ConnectorConfig> {
        self.connectors.get(id).filter(|c| c.enabled)
    }

    /// Environment variables fill in anything the config file leaves empty,
    /// which keeps `pnpm tauri dev` easy.
    fn apply_env(&mut self) {
        if self.ranking.ai.api_key.as_deref().is_none_or(str::is_empty) {
            self.ranking.ai.api_key = std::env::var("ANTHROPIC_API_KEY")
                .ok()
                .filter(|s| !s.is_empty());
        }
        if !self.connectors.contains_key("github")
            && let Ok(token) = std::env::var("GITHUB_TOKEN").map(|t| t.trim().to_string())
            && !token.is_empty()
        {
            let mut settings = serde_json::Map::new();
            settings.insert("token".into(), token.into());
            self.connectors.insert(
                "github".into(),
                ConnectorConfig {
                    enabled: true,
                    settings,
                    runs_on: Default::default(),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_harness_keeps_its_own_model() {
        let mut a = AgentConfig {
            kind: Some(AgentKind::ClaudeCode),
            ..Default::default()
        };
        a.set_model(AgentKind::ClaudeCode, Some("opus".into()));
        a.set_model(
            AgentKind::OpenCode,
            Some(" anthropic/claude-sonnet-5-5 ".into()),
        );
        assert_eq!(a.model_for(AgentKind::ClaudeCode), Some("opus"));
        assert_eq!(
            a.model_for(AgentKind::OpenCode),
            Some("anthropic/claude-sonnet-5-5")
        );
        assert_eq!(a.model.as_deref(), Some("opus"));
        a.set_model(AgentKind::ClaudeCode, None);
        assert_eq!(a.model_for(AgentKind::ClaudeCode), None);
        assert_eq!(a.model, None);
    }

    #[test]
    fn an_older_single_model_belongs_to_the_harness_in_use() {
        let a = AgentConfig {
            kind: Some(AgentKind::OpenCode),
            model: Some("openai/gpt-5".into()),
            ..Default::default()
        };
        assert_eq!(a.model_for(AgentKind::OpenCode), Some("openai/gpt-5"));
        assert_eq!(a.model_for(AgentKind::ClaudeCode), None);
    }

    #[test]
    fn each_harness_keeps_its_own_command() {
        let a = AgentConfig {
            kind: Some(AgentKind::ClaudeCode),
            command: Some("/opt/claude".into()),
            commands: [("antigravity".to_string(), " /opt/agy ".to_string())].into(),
            ..Default::default()
        };
        assert_eq!(a.command_for(AgentKind::ClaudeCode), Some("/opt/claude"));
        assert_eq!(a.command_for(AgentKind::Antigravity), Some("/opt/agy"));
        assert_eq!(a.command_for(AgentKind::Codex), None);
    }

    #[test]
    fn storage_limit_defaults_to_5_gb_but_can_be_off() {
        let old: StorageConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(old.keep_days, 7);
        assert_eq!(old.max_bytes(), Some(5 * 1024 * 1024 * 1024));
        let off: StorageConfig = serde_json::from_str(r#"{"max_gb": null}"#).unwrap();
        assert_eq!(off.max_bytes(), None);
        let cfg: TabConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.storage, StorageConfig::default());
    }

    #[test]
    fn work_folders_must_exist() {
        let dir = std::env::temp_dir();
        assert_eq!(folder_problem(&dir.display().to_string()), None);
        assert_eq!(folder_problem("  "), None);
        let gone = dir.join(format!("tab-gone-{}", uuid::Uuid::new_v4()));
        assert!(
            folder_problem(&gone.display().to_string())
                .unwrap()
                .contains("doesn't exist")
        );
        assert!(folder_problem("~/code").unwrap().contains("full path"));
        let file = dir.join(format!("tab-file-{}", uuid::Uuid::new_v4()));
        std::fs::write(&file, "").unwrap();
        let problem = folder_problem(&file.display().to_string());
        let _ = std::fs::remove_file(&file);
        assert!(problem.unwrap().contains("not a folder"));
    }

    #[test]
    fn secrets_in_an_old_config_move_to_the_vault() {
        // macOS would touch the real keychain.
        if cfg!(target_os = "macos") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tab-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        // What an older version wrote.
        std::fs::write(
            &path,
            r#"{"connectors":{"email":{"enabled":true,"settings":{"host":"imap.example.com","username":"me@example.com","password":"hunter2"}},"github":{"enabled":true,"settings":{"token":"ghp_x"}}},"ranking":{"ai":{"api_key":"sk-ant-x"}}}"#,
        )
        .unwrap();

        let cfg = TabConfig::load(&path).unwrap();
        assert_eq!(cfg.connectors["email"].str("password"), Some("hunter2"));
        assert_eq!(cfg.connectors["github"].str("token"), Some("ghp_x"));
        assert_eq!(cfg.ranking.ai.api_key.as_deref(), Some("sk-ant-x"));
        let file = std::fs::read_to_string(&path).unwrap();
        for s in ["hunter2", "ghp_x", "sk-ant-x"] {
            assert!(!file.contains(s), "{s} is still in config.json");
        }
        assert!(file.contains("imap.example.com"));
        assert!(dir.join(crate::secrets::DIR).is_dir());

        // Changing and removing secrets sticks across launches.
        let mut next = cfg.clone();
        next.connectors
            .get_mut("email")
            .unwrap()
            .settings
            .insert("password".into(), "new".into());
        next.connectors.remove("github");
        next.save(&path).unwrap();
        let again = TabConfig::load(&path).unwrap();
        assert_eq!(again.connectors["email"].str("password"), Some("new"));
        assert!(!again.connectors.contains_key("github"));
        next.connectors
            .insert("github".into(), ConnectorConfig::on());
        next.save(&path).unwrap();
        let back = TabConfig::load(&path).unwrap();
        assert_eq!(back.connectors["github"].str("token"), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn load_keeps_saved_tab_settings() {
        let path = std::env::temp_dir().join(format!("tab-config-{}.json", uuid::Uuid::new_v4()));
        let mut cfg = TabConfig::default();
        let mut tab = ConnectorConfig::on();
        tab.settings.insert("semantic_search".into(), true.into());
        cfg.connectors.insert("tab".into(), tab);
        cfg.save(&path).unwrap();

        let loaded = TabConfig::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let tab = loaded.connectors.get("tab").unwrap();
        assert!(tab.enabled);
        assert_eq!(tab.settings.get("semantic_search"), Some(&true.into()));
    }
}
