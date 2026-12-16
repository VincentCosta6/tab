//! tab's local MCP server (Streamable HTTP, JSON responses).
//!
//! Agents started by tab get it automatically; any other MCP client can use
//! it with the URL and token from Settings. Listens on 127.0.0.1 only and
//! requires the bearer token on every request.
//!
//! Tools:
//! * Session-only settings, thread control, coordinator retrieval and
//!   result cards are in [`controls`].
//! * `tab_search`, `tab_get_item`: read the queue.
//! * `tab_add_found`: file something relevant under the item's Found section.
//! * `tab_attach_context`: attach a queue item (or link) as Context.
//! * `tab_create_task`: create a tab task, optionally scheduled. From a
//!   chat on a task, the new one is linked both ways (each in the other's
//!   Context), and `start_agent` can put an agent on it right away.
//!   The new task is a follow-up of the chat's task, so the queue shows it
//!   under that one, and `after` orders it behind other tasks.
//! * `tab_update_task`: change a task made in tab: its title, details,
//!   priority or due time (rescheduling it).
//! * `tab_link_tasks`: order tasks (what has to be done first) and nest or
//!   un-nest follow-ups.
//! * `tab_graph_search`, `tab_graph_expand`: the knowledge graph (repos,
//!   people, tickets, projects) and the items around each node.
//! * `tab_project`, `tab_project_note`, `tab_project_update`,
//!   `tab_project_repo`: a project's overview (what it is, its rules, repos,
//!   notes and recent work), and what agents keep current for the next chat.
//! * `tab_list_connections`, `tab_find_email_server`, `tab_configure_connection`,
//!   `tab_ask_for_secret`, `tab_test_connection`: the setup assistant. Agents
//!   fill in everything but secrets; secrets go through a card in the chat
//!   that the person types into, so the agent never sees them.
//! * `tab_list_actions`, `tab_list_workflows`, `tab_save_workflow`,
//!   `tab_test_workflow`: build workflows. Agents draft and dry-run them;
//!   only the person turns one on.
//! * `tab_run_workflow`, `tab_get_workflow_run`: start a workflow the
//!   person turned on, and follow the run. Every guardrail applies; a
//!   blocked step waits for the person, never for an agent.
//! * `tab_workflow_stats`, `tab_workflow_failures`: how a workflow is
//!   doing (rates, time, spend, models, what fails) and what's suggested,
//!   so the builder's assistant and coordinators can improve it.
//! * `tab_vault_search`, `tab_vault_get` (a project's coordinator) and
//!   `tab_vault_request` (its other threads): the end-to-end encrypted
//!   vault ([`crate::e2e`]), listed only to chats the person drives on the
//!   device holding its key. Values are masked unless the person releases
//!   them on a card in the chat.
//! * `tab_browser_*`: agents in tab's browser ([`crate::browser_agent`],
//!   `docs/agent-browser.md`): reading pages, and with the person's
//!   approved plan, acting on them. Listed only to chats the person drives
//!   on this computer, once they turn it on.
//! * `approve`: Claude Code's `--permission-prompt-tool`; asks the person.
//!
//! It also fronts the remote MCP servers the person connected
//! ([`crate::remote_mcp`]): `/mcp/<id>` forwards a chat's requests with the
//! sign-in added and each tool's allowed / ask / off choice applied, and
//! `/oauth/callback` is where the browser comes back after signing in.

mod controls;
pub use controls::SettingsPatch;

use std::sync::Arc;

use async_trait::async_trait;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use chrono::Utc;
use serde_json::{Value, json};

use crate::agents::{AgentHub, Decision, summarize_tool};
use crate::config::ConnectorConfig;
use crate::engine::EngineEvent;
use crate::model::Session;
use crate::model::{
    Change, ConnectorInfo, ContextSection, Entity, ItemState, LinkKind, NewContext, NewTask,
    Preview, Project, ProjectNote, ProjectRepo, ProjectResource, QueueItem, SettingKind, TaskEdit,
};
use crate::sandbox::broker;
use crate::store::{AuditEntry, Store};
use crate::workflow::{self, Run, SavedBy, Workflow};
use tab_domain::CliEffect;

/// What the MCP server needs from the running engine.
#[async_trait]
pub trait EngineAccess: Send + Sync + 'static {
    async fn update_chat_settings(&self, _patch: SettingsPatch) -> anyhow::Result<()> {
        anyhow::bail!("settings can't be changed from here")
    }
    async fn create_task(&self, task: NewTask) -> anyhow::Result<QueueItem>;
    async fn preview(&self, item_id: &str) -> anyhow::Result<Preview>;
    /// Changes a task made in tab (title, details, priority, due time).
    async fn update_task(&self, _id: &str, _edit: TaskEdit) -> anyhow::Result<QueueItem> {
        anyhow::bail!("tasks can't be changed from here")
    }

    /// Connector types and their live state.
    async fn connectors(&self) -> anyhow::Result<Vec<ConnectorInfo>> {
        anyhow::bail!("connections can't be changed from here")
    }
    /// One connection's saved settings, secrets included. Never sent to agents.
    async fn connector_config(&self, _id: &str) -> anyhow::Result<Option<ConnectorConfig>> {
        anyhow::bail!("connections can't be changed from here")
    }
    /// Saves one connection and restarts the engine with it.
    async fn save_connector(&self, _id: &str, _cfg: ConnectorConfig) -> anyhow::Result<()> {
        anyhow::bail!("connections can't be changed from here")
    }
    /// The token a connection's CLI runs with: its own setting, or for
    /// GitHub the GitHub CLI's sign-in. Never sent to agents.
    async fn cli_token(&self, connector: &str) -> Option<String> {
        let cfg = self.connector_config(connector).await.ok().flatten();
        if let Some(t) = cfg.as_ref().and_then(|c| c.str("token")) {
            return Some(t.to_string());
        }
        if connector == "github" {
            return tokio::task::spawn_blocking(crate::gh::token)
                .await
                .ok()
                .flatten();
        }
        None
    }
    /// The things behind `pages` changed (an agent merged a pull request):
    /// drop what tab cached about them and refresh what shows them. See
    /// [`crate::engine::Engine::pages_changed`].
    async fn pages_changed(&self, connector: &str, pages: &[String]) {
        crate::connectors::forget_pages(connector, pages);
    }
    /// Saves the person's choice for one tool of a remote MCP server
    /// ("Always allow" in a chat).
    async fn set_remote_tool_policy(
        &self,
        _server: &str,
        _tool: &str,
        _policy: crate::remote_mcp::ToolPolicy,
    ) -> anyhow::Result<()> {
        anyhow::bail!("connections can't be changed from here")
    }
    /// Dry-runs a workflow, on an item if given. Nothing changes.
    async fn dry_run_workflow(
        &self,
        _w: Workflow,
        _item_id: Option<String>,
    ) -> anyhow::Result<Run> {
        anyhow::bail!("workflows can't be tested from here")
    }
    /// The gateway, for agents reading pages ([`crate::browser_agent`]).
    fn gateway(&self) -> Option<Arc<crate::gateway::Gateway>> {
        None
    }
    /// What the person lets agents do with the browser (Settings → Browser).
    async fn browser_config(&self) -> crate::config::BrowserConfig {
        Default::default()
    }
    /// Whether agent tabs can be read and acted on live (an isolated script
    /// world; macOS today). Without, agents read pages as text.
    fn live_pages(&self) -> bool {
        false
    }
    /// Runs one of tab's page ops in an agent tab's isolated world.
    async fn browser_page(
        &self,
        _tab_id: &str,
        _op: &crate::browser_agent::page::Op,
    ) -> anyhow::Result<Value> {
        anyhow::bail!("live pages aren't available here")
    }
    /// A PNG of an agent tab, `width` points wide.
    async fn browser_screenshot(&self, _tab_id: &str, _width: f64) -> anyhow::Result<Vec<u8>> {
        anyhow::bail!("screenshots aren't available here")
    }
    /// Copies the person's login for `site` into an agent tab's own store.
    async fn browser_lend(&self, _tab_id: &str, _site: &str) -> anyhow::Result<usize> {
        anyhow::bail!("lending a login isn't available here")
    }
    /// Starts an enabled workflow for real, for the agent chat `session`.
    async fn run_workflow_for_agent(
        &self,
        _workflow_id: String,
        _item_id: Option<String>,
        _session: Option<String>,
    ) -> anyhow::Result<workflow::runtime::AgentRun> {
        anyhow::bail!("workflows can't be run from here")
    }
}

pub struct McpServer {
    pub store: Arc<Store>,
    pub hub: Arc<AgentHub>,
    pub engine: Arc<dyn EngineAccess>,
    pub events: tokio::sync::broadcast::Sender<EngineEvent>,
    pub token: String,
}

/// Starts the server on the first free port from `port`. Returns the URL.
pub async fn serve(server: Arc<McpServer>, port: u16) -> anyhow::Result<String> {
    let mut listener = None;
    for p in port..port.saturating_add(20) {
        if let Ok(l) = tokio::net::TcpListener::bind(("127.0.0.1", p)).await {
            listener = Some(l);
            break;
        }
    }
    let listener = listener.ok_or_else(|| anyhow::anyhow!("no free port for the MCP server"))?;
    let url = format!("http://{}/mcp", listener.local_addr()?);
    server
        .hub
        .remote_mcp()
        .set_loopback(&format!("http://{}", listener.local_addr()?));
    let app = Router::new()
        .route(
            "/mcp",
            post(handle).get(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route("/mcp/{server}", axum::routing::any(handle_remote))
        .route("/oauth/callback", axum::routing::get(handle_oauth_callback))
        .route("/cli", post(handle_cli))
        .route("/hooks/pre-tool", post(handle_pre_tool))
        .route(
            "/git/{session}/{connector}/{*rest}",
            axum::routing::any(handle_git),
        )
        .with_state(server);
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            tracing::error!(error = %e, "MCP server stopped");
        }
    });
    Ok(url)
}

/// The token one chat uses with tab: it names the chat, so a chat can't
/// act as another (a review chat can't borrow the person's own chat's
/// trust). Derived from tab's own token, which only tab and the person see.
pub fn chat_token(master: &str, session: &str) -> String {
    use sha2::{Digest, Sha256};
    let d = Sha256::digest(format!("tab-chat\n{master}\n{session}"));
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
}

/// tab's own token: the person's MCP clients, from Settings.
fn authed(s: &McpServer, headers: &HeaderMap) -> bool {
    bearer(headers).is_some_and(|t| !s.token.is_empty() && crate::hub_tls::same_secret(t, &s.token))
}

/// This chat's own token.
fn authed_chat(s: &McpServer, headers: &HeaderMap, session: &str) -> bool {
    !s.token.is_empty()
        && !session.is_empty()
        && bearer(headers)
            .is_some_and(|t| crate::hub_tls::same_secret(t, &chat_token(&s.token, session)))
}

/// `tab __tab_cli`: a chat's `gh` or `git` command, run by tab with the
/// connection's token (see [`crate::sandbox::broker`]).
async fn handle_cli(State(s): State<Arc<McpServer>>, headers: HeaderMap, body: String) -> Response {
    if s.hub.remote_mcp().in_cloud() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let id = headers
        .get("x-tab-session")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if !authed_chat(&s, &headers, &id) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response();
    }
    let session = s.store.session_get(&id).ok().flatten();
    let Some(session) = session else {
        return (
            StatusCode::FORBIDDEN,
            "only tab's chats can run commands through tab",
        )
            .into_response();
    };
    let Ok(req) = serde_json::from_str::<broker::Request>(&body) else {
        return (StatusCode::BAD_REQUEST, "unreadable command").into_response();
    };
    let reply = s.run_cli(&session, req).await;
    axum::Json(reply).into_response()
}

/// Claude Code's `PreToolUse` hook for a chat (see
/// `agents::claude::Unanswered`): holds the agent's tool call while the
/// person's mid-turn message waits for a reply. Anything else lets it run.
async fn handle_pre_tool(
    State(s): State<Arc<McpServer>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let id = headers
        .get("x-tab-session")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if !authed_chat(&s, &headers, &id) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response();
    }
    let input: Value = serde_json::from_str(&body).unwrap_or_default();
    // A subagent's calls: the person talks to the main agent.
    let main = input.get("agent_id").is_none_or(Value::is_null);
    let reason = match input["tool_use_id"].as_str() {
        Some(call) if main => s.hub.hold_tool(&id, call).await,
        _ => None,
    };
    axum::Json(match reason {
        Some(reason) => json!({ "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        } }),
        None => json!({}),
    })
    .into_response()
}

/// Headers a chat's MCP client sends that the remote server needs too.
const REMOTE_REQUEST_HEADERS: [&str; 5] = [
    "content-type",
    "accept",
    "mcp-session-id",
    "mcp-protocol-version",
    "last-event-id",
];

/// A chat's request to a remote MCP server the person connected. tab adds
/// the sign-in, so the agent never holds it, and applies the person's
/// choice for each tool: off tools aren't listed and can't be called, and
/// "ask" tools wait for the person in the chat.
async fn handle_remote(
    State(s): State<Arc<McpServer>>,
    axum::extract::Path(server): axum::extract::Path<String>,
    method: axum::http::Method,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let id = headers
        .get("x-tab-session")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    if !authed_chat(&s, &headers, &id) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response();
    }
    let Some(session) = s.store.session_get(&id).ok().flatten() else {
        return (StatusCode::FORBIDDEN, "only tab's chats can use this").into_response();
    };
    let remote = s.hub.remote_mcp().clone();
    // On a computer, only chats the person drives. A cloud runner only runs
    // jobs, and gets only what the person allowed in the cloud column.
    if !remote.in_cloud() && s.hub.policy(&session).trust != crate::sandbox::Trust::Person {
        return (
            StatusCode::FORBIDDEN,
            "connected MCP servers are only for chats you drive",
        )
            .into_response();
    }
    if remote.in_cloud()
        && let Some(e) = remote.stand_in(&server)
    {
        return handle_elsewhere(&remote, &session.id, &e, &method, &body);
    }
    if !remote.usable().contains(&server) {
        return (StatusCode::NOT_FOUND, "that MCP server isn't connected").into_response();
    }

    // `Some(first page)` when the request lists tools.
    let mut lists_tools = None;
    if method == axum::http::Method::POST {
        let Ok(req) = serde_json::from_slice::<Value>(&body) else {
            return json_response(rpc_error(Value::Null, -32700, "parse error"));
        };
        let reqs: Vec<&Value> = match &req {
            Value::Array(a) => a.iter().collect(),
            v => vec![v],
        };
        for r in reqs {
            match r["method"].as_str() {
                Some("tools/list") => lists_tools = Some(r["params"]["cursor"].is_null()),
                Some("tools/call") => {
                    let tool = r["params"]["name"].as_str().unwrap_or_default();
                    if let Some(why) = s
                        .check_remote_tool(&session, &server, tool, &r["params"]["arguments"])
                        .await
                    {
                        return json_response(json!({
                            "jsonrpc": "2.0",
                            "id": r["id"],
                            "result": { "content": [{ "type": "text", "text": why }], "isError": true }
                        }));
                    }
                }
                _ => {}
            }
        }
    }

    if remote.is_local(&server) {
        return handle_local(&s, &remote, &server, &method, &body).await;
    }

    let forward: Vec<(String, String)> = REMOTE_REQUEST_HEADERS
        .iter()
        .filter_map(|h| {
            let v = headers.get(*h)?.to_str().ok()?;
            Some((h.to_string(), v.to_string()))
        })
        .collect();
    let Ok(m) = reqwest::Method::from_bytes(method.as_str().as_bytes()) else {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    };
    let r = match remote
        .send(
            &server,
            m,
            &forward,
            (!body.is_empty()).then(|| body.clone()),
        )
        .await
    {
        Ok(r) => r,
        Err(e) => {
            // A sign-in that stopped working shows in Connections, and in
            // the cloud, on the job.
            if remote.in_cloud() && remote.get(&server).is_some_and(|c| c.sign_in) {
                remote.note_gap(
                    &session.id,
                    tab_domain::runner::CloudGap {
                        connection: server.clone(),
                        name: remote.get(&server).map(|c| c.name).unwrap_or_default(),
                        tool: None,
                        why: tab_domain::runner::GapKind::SignIn,
                    },
                );
            }
            let _ = s.events.send(EngineEvent::ConfigChanged);
            return (StatusCode::BAD_GATEWAY, e.to_string()).into_response();
        }
    };
    let status = StatusCode::from_u16(r.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let ct = crate::remote_mcp::content_type(r.headers());
    let mut out = Response::builder().status(status);
    for h in ["content-type", "mcp-session-id", "cache-control"] {
        if let Some(v) = r.headers().get(h).and_then(|v| v.to_str().ok()) {
            out = out.header(h, v);
        }
    }
    let body = match lists_tools {
        Some(first_page) if status.is_success() => {
            let text = r.text().await.unwrap_or_default();
            for m in crate::remote_mcp::messages(&ct, &text) {
                if let Some(t) = m["result"]["tools"].as_array() {
                    remote.saw_tools(&server, t, first_page);
                }
            }
            axum::body::Body::from(crate::remote_mcp::rewrite(&ct, &text, |v| {
                if let Some(t) = v["result"]["tools"].as_array_mut() {
                    t.retain(|t| !remote.hidden(&server, t["name"].as_str().unwrap_or_default()));
                }
            }))
        }
        _ => axum::body::Body::from_stream(r.bytes_stream()),
    };
    out.body(body)
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// A chat's request to a local server tab runs (an imported `npx …`
/// server): each message goes to the process over stdio, and the replies
/// come back as plain JSON. Tool choices were already checked.
async fn handle_local(
    s: &McpServer,
    remote: &crate::remote_mcp::RemoteMcp,
    server: &str,
    method: &axum::http::Method,
    body: &[u8],
) -> Response {
    match *method {
        axum::http::Method::POST => {}
        // No session to end: the process is shared and stays up.
        axum::http::Method::DELETE => return StatusCode::OK.into_response(),
        _ => return StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return json_response(rpc_error(Value::Null, -32700, "parse error"));
    };
    let (batch, msgs) = match req {
        Value::Array(a) => (true, a),
        v => (false, vec![v]),
    };
    let mut out = Vec::new();
    for m in &msgs {
        match remote.forward_local(server, m).await {
            Ok(Some(mut r)) => {
                if m["method"] == "tools/list"
                    && let Some(t) = r["result"]["tools"].as_array_mut()
                {
                    remote.saw_tools(server, t, m["params"]["cursor"].is_null());
                    t.retain(|t| !remote.hidden(server, t["name"].as_str().unwrap_or_default()));
                }
                out.push(r);
            }
            Ok(None) => {}
            Err(e) => {
                let _ = s.events.send(EngineEvent::ConfigChanged);
                if let Some(id) = m.get("id").filter(|v| !v.is_null()) {
                    out.push(rpc_error(id.clone(), -32603, &e.to_string()));
                }
            }
        }
    }
    replies(batch, out)
}

fn replies(batch: bool, mut out: Vec<Value>) -> Response {
    match (batch, out.len()) {
        (_, 0) => StatusCode::ACCEPTED.into_response(),
        (false, _) => json_response(out.remove(0)),
        (true, _) => json_response(Value::Array(out)),
    }
}

/// The one tool a cloud job sees for a connection the person has on a
/// computer but not in tab cloud.
pub const REQUEST_ACCESS: &str = "request_access";

/// On a cloud runner, a connection the person has on a computer but not
/// here: tab answers for it with one tool, so a job that needs it can say
/// so, and the person gets a one-click fix ("Allow in cloud").
fn handle_elsewhere(
    remote: &crate::remote_mcp::RemoteMcp,
    session: &str,
    e: &crate::remote_mcp::Elsewhere,
    method: &axum::http::Method,
    body: &[u8],
) -> Response {
    use tab_domain::runner::{CloudGap, GapKind};
    match *method {
        axum::http::Method::POST => {}
        axum::http::Method::DELETE => return StatusCode::OK.into_response(),
        _ => return StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
    let Ok(req) = serde_json::from_slice::<Value>(body) else {
        return json_response(rpc_error(Value::Null, -32700, "parse error"));
    };
    let (batch, msgs) = match req {
        Value::Array(a) => (true, a),
        v => (false, vec![v]),
    };
    let why = match e.why {
        GapKind::OnlyOnComputer => format!(
            "{} only works on the person's computer, so tab cloud jobs can't use it.",
            e.name
        ),
        GapKind::SignIn => format!(
            "{} is allowed in tab cloud jobs, but its sign-in for tab cloud needs redoing.",
            e.name
        ),
        _ => format!(
            "{} is connected on the person's computer but isn't allowed in tab cloud jobs yet.",
            e.name
        ),
    };
    let mut out = Vec::new();
    for m in &msgs {
        let id = m.get("id").filter(|v| !v.is_null()).cloned();
        let Some(id) = id else {
            continue; // a notification
        };
        let result = match m["method"].as_str().unwrap_or_default() {
            "initialize" => json!({
                "protocolVersion": m["params"]["protocolVersion"]
                    .as_str()
                    .unwrap_or(crate::remote_mcp::PROTOCOL_VERSION),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": e.id, "version": "tab" },
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": [{
                "name": REQUEST_ACCESS,
                "description": format!(
                    "{why} Its tools aren't here. Call this if the task needs {}: tab will ask the person to allow it. Then finish what you can without it.",
                    e.name
                ),
                "inputSchema": {
                    "type": "object",
                    "properties": { "need": { "type": "string", "description": "What you needed it for, in a few words." } },
                },
                "annotations": { "readOnlyHint": true },
            }] }),
            "tools/call" if m["params"]["name"] == REQUEST_ACCESS => {
                remote.note_gap(
                    session,
                    CloudGap {
                        connection: e.id.clone(),
                        name: e.name.clone(),
                        tool: None,
                        why: e.why,
                    },
                );
                json!({ "content": [{ "type": "text", "text": format!(
                    "Noted. tab will show the person a way to fix it ({why}) Finish what you can without {}, and end by saying what's left that needs it.",
                    e.name
                ) }] })
            }
            "tools/call" => {
                out.push(rpc_error(id, -32602, "unknown tool"));
                continue;
            }
            _ => {
                out.push(rpc_error(id, -32601, "method not found"));
                continue;
            }
        };
        out.push(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }
    replies(batch, out)
}

/// Where the browser lands after signing in to a remote MCP server.
async fn handle_oauth_callback(
    State(s): State<Arc<McpServer>>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Response {
    use crate::account::{html_escape, page};
    let error = q
        .get("error_description")
        .or_else(|| q.get("error"))
        .map(String::as_str);
    let state = q.get("state").map(String::as_str).unwrap_or_default();
    if crate::mail_oauth::is_pending(state) {
        let result = finish_mail_sign_in(&s, state, q.get("code").map(String::as_str), error).await;
        let _ = s.events.send(EngineEvent::ConfigChanged);
        let html = match result {
            Ok(address) => page(
                &format!("Signed in as {}", html_escape(&address)),
                "tab is reading your mail now. You can close this tab and go back to tab.",
            ),
            Err(e) => page("Sign-in didn't finish", &html_escape(&e.to_string())),
        };
        return ([("content-type", "text/html; charset=utf-8")], html).into_response();
    }
    let result = s
        .hub
        .remote_mcp()
        .finish_sign_in(state, q.get("code").map(String::as_str), error)
        .await;
    let _ = s.events.send(EngineEvent::ConfigChanged);
    let html = match result {
        Ok(name) => page(
            &format!("Connected to {}", html_escape(&name)),
            "You can close this tab and go back to tab.",
        ),
        Err(e) => page("Sign-in didn't finish", &html_escape(&e.to_string())),
    };
    ([("content-type", "text/html; charset=utf-8")], html).into_response()
}

/// Keeps an email sign-in and points the email connection at it: the
/// provider's IMAP server, the address that signed in, no password.
async fn finish_mail_sign_in(
    s: &McpServer,
    state: &str,
    code: Option<&str>,
    error: Option<&str>,
) -> anyhow::Result<String> {
    let signed = crate::mail_oauth::finish(state, code, error).await?;
    let mut cfg = s
        .engine
        .connector_config("email")
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let set = |cfg: &mut ConnectorConfig, k: &str, v: Value| {
        cfg.settings.insert(k.into(), v);
    };
    set(&mut cfg, "auth", signed.provider.id().into());
    set(&mut cfg, "host", signed.provider.imap_host().into());
    set(&mut cfg, "port", 993.into());
    set(&mut cfg, "username", signed.address.clone().into());
    cfg.settings.remove("password");
    cfg.enabled = true;
    s.engine.save_connector("email", cfg).await?;
    Ok(signed.address)
}

fn upstream_client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .user_agent("git/2 (tab)")
            .build()
            .expect("reqwest client")
    })
}

/// A chat's git traffic to a host a connection signs in (see
/// `broker::git_config`). tab forwards it with the connection's token, so
/// git in the chat never holds it, and checks a push's ref updates first.
async fn handle_git(
    State(s): State<Arc<McpServer>>,
    axum::extract::Path((session, connector, rest)): axum::extract::Path<(String, String, String)>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    method: axum::http::Method,
    headers: HeaderMap,
    body: axum::body::Body,
) -> Response {
    if s.hub.remote_mcp().in_cloud() {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !authed_chat(&s, &headers, &session) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response();
    }
    let Some(session) = s.store.session_get(&session).ok().flatten() else {
        return (StatusCode::FORBIDDEN, "only tab's chats can use this").into_response();
    };
    let Some((tool, base)) = broker::all().into_iter().find_map(|b| match &b.cli.auth {
        tab_domain::CliAuth::GitEndpoint { url, .. } if b.connector == connector => {
            let url = url.clone();
            Some((b, url))
        }
        _ => None,
    }) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // `owner/repo(.git)/info/refs`, `…/git-upload-pack`, `…/git-receive-pack`.
    let service = ["info/refs", "git-upload-pack", "git-receive-pack"]
        .into_iter()
        .find(|e| rest.ends_with(e));
    let Some(service) = service else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let repo = rest
        .trim_end_matches(service)
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_string();
    if repo.split('/').filter(|p| !p.is_empty()).count() != 2 || repo.contains("..") {
        return StatusCode::NOT_FOUND.into_response();
    }
    #[cfg(test)]
    let base = tests::UPSTREAM.lock().unwrap().clone().unwrap_or(base);
    let mut url = format!("{}/{rest}", base.trim_end_matches('/'));
    if let Some(q) = query {
        url = format!("{url}?{q}");
    }
    let token = s.engine.cli_token(&tool.connector).await;
    let started = std::time::Instant::now();

    // Pushes: read the ref updates, and ask the person when that's due.
    let mut stream = body.into_data_stream();
    let mut prefix: Vec<u8> = Vec::new();
    let mut pushed: Vec<broker::RefUpdate> = Vec::new();
    let mut effect = if service == "git-receive-pack" {
        CliEffect::Write
    } else {
        CliEffect::Read
    };
    if service == "git-receive-pack" && method == axum::http::Method::POST {
        use futures_util::StreamExt;
        let parsed = loop {
            if let Some(p) = broker::parse_push(&prefix) {
                break Some(p);
            }
            match stream.next().await {
                Some(Ok(chunk)) => prefix.extend_from_slice(&chunk),
                _ => break None,
            }
            if prefix.len() > 1 << 20 {
                break None;
            }
        };
        let Some((updates, caps, _)) = parsed else {
            return (StatusCode::BAD_REQUEST, "unreadable push").into_response();
        };
        let mut what = Vec::new();
        for u in &updates {
            let (e, w) = if u.deletes() {
                (CliEffect::Destructive, format!("delete {}", u.short()))
            } else if u.creates() {
                (CliEffect::Write, format!("create {}", u.short()))
            } else if fast_forward(&session.cwd, &u.old, &u.new).await {
                (CliEffect::Write, format!("update {}", u.short()))
            } else if own_branch(&s.store, &session.id, &repo, u) {
                (
                    CliEffect::Write,
                    format!("force-update {} (its own branch)", u.short()),
                )
            } else {
                (
                    CliEffect::Destructive,
                    format!("force-update {} (rewrites its history)", u.short()),
                )
            };
            if e == CliEffect::Destructive {
                effect = CliEffect::Destructive;
            }
            what.push(w);
        }
        let policy = s.hub.policy(&session);
        let ask = effect == CliEffect::Destructive
            || (effect == CliEffect::Write && policy.trust != crate::sandbox::Trust::Person);
        if ask {
            let summary = format!("Push to {repo}: {}", what.join(", "));
            let decision = s
                .hub
                .request_approval(
                    &session.id,
                    "git",
                    summary,
                    json!({ "repo": repo, "updates": what, "connection": tool.connector }),
                )
                .await;
            if let Decision::Deny(why) = decision {
                // Let git finish sending, then turn it down the way it understands.
                use futures_util::StreamExt;
                while stream.next().await.is_some() {}
                let why = format!("the person didn't allow this push: {why}");
                s.log_cli(
                    &tool.connector,
                    &session.id,
                    effect,
                    &format!("git push {repo} ({})", what.join(", ")),
                    1,
                    started,
                    Some(why.clone()),
                );
                return (
                    [(
                        axum::http::header::CONTENT_TYPE,
                        "application/x-git-receive-pack-result",
                    )],
                    broker::push_refused(&updates, &caps, &why),
                )
                    .into_response();
            }
        }
        pushed = updates;
    }

    let mut req = upstream_client().request(method.clone(), &url);
    for h in [
        "content-type",
        "accept",
        "content-encoding",
        "git-protocol",
        "accept-encoding",
    ] {
        if let Some(v) = headers.get(h) {
            req = req.header(h, v);
        }
    }
    if let Some(t) = &token {
        use base64::Engine as _;
        req = req.header(
            "authorization",
            format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{t}"))
            ),
        );
    }
    if method == axum::http::Method::POST {
        use futures_util::StreamExt;
        let head = futures_util::stream::once(async move {
            Ok::<_, axum::Error>(axum::body::Bytes::from(prefix))
        });
        req = req.body(reqwest::Body::wrap_stream(head.chain(stream)));
    }
    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_GATEWAY,
                format!("reaching GitHub failed: {e}"),
            )
                .into_response();
        }
    };
    let status = resp.status();
    if service != "info/refs" {
        let label = if pushed.is_empty() {
            format!("git fetch {repo}")
        } else {
            format!(
                "git push {repo} ({})",
                pushed
                    .iter()
                    .map(|u| u.short().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let ok = status.is_success();
        s.log_cli(
            &tool.connector,
            &session.id,
            effect,
            &label,
            if ok { 0 } else { 1 },
            started,
            (!ok).then(|| status.to_string()),
        );
        if ok {
            remember_branches(&s.store, &session.id, &repo, &pushed);
        }
        if ok && !pushed.is_empty() {
            let change = tab_domain::CliChange {
                connector: tool.connector.clone(),
                command: label,
                effect,
                resource: "branch".into(),
                repo: Some(repo.clone()),
                number: None,
                url: tool.cli.page("branch", Some(&repo), None),
            };
            s.engine
                .pages_changed(&change.connector, change.url.as_slice())
                .await;
            let _ = s.events.send(EngineEvent::CliChanged {
                session_id: session.id.clone(),
                change,
            });
        }
    }
    let mut out = Response::builder().status(status.as_u16());
    for h in [
        "content-type",
        "cache-control",
        "content-encoding",
        "expires",
        "pragma",
    ] {
        if let Some(v) = resp.headers().get(h) {
            out = out.header(h, v.as_bytes());
        }
    }
    out.body(axum::body::Body::from_stream(resp.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

/// Whether a chat may rewrite this branch without asking: it created the
/// branch, and the branch is still at the commit the chat last pushed, so
/// nobody else's commits would be lost.
fn own_branch(store: &Store, session: &str, repo: &str, u: &broker::RefUpdate) -> bool {
    u.name.starts_with("refs/heads/")
        && matches!(
            store.session_branch_head(session, repo, &u.name),
            Ok(Some(head)) if head == u.old
        )
}

/// After a push goes through, tracks the branches the chat created and
/// what it last pushed to them.
fn remember_branches(store: &Store, session: &str, repo: &str, pushed: &[broker::RefUpdate]) {
    for u in pushed.iter().filter(|u| u.name.starts_with("refs/heads/")) {
        let r = if u.deletes() {
            store.session_branch_forget(session, repo, &u.name)
        } else if u.creates()
            || matches!(
                store.session_branch_head(session, repo, &u.name),
                Ok(Some(_))
            )
        {
            store.session_branch_set(session, repo, &u.name, &u.new)
        } else {
            Ok(())
        };
        if let Err(e) = r {
            tracing::warn!("couldn't record pushed branch {}: {e}", u.name);
        }
    }
}

/// Whether `new` keeps `old`'s history (a fast-forward). GitHub doesn't
/// have the new commits before the push, so this asks the chat's checkout,
/// which does. When it can't tell, the push counts as a force push and the
/// person is asked.
async fn fast_forward(cwd: &str, old: &str, new: &str) -> bool {
    let Ok(git) = which::which("git") else {
        return false;
    };
    let cwd = std::path::Path::new(cwd);
    let cfg = broker::git_hardening(&git, cwd).await;
    let mut cmd = crate::agents::command(&git);
    cmd.args(["merge-base", "--is-ancestor", old, new])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .env("GIT_CONFIG_COUNT", cfg.len().to_string());
    for (i, (k, v)) in cfg.iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{i}"), k);
        cmd.env(format!("GIT_CONFIG_VALUE_{i}"), v);
    }
    matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), cmd.status()).await,
        Ok(Ok(st)) if st.success()
    )
}

async fn handle(State(s): State<Arc<McpServer>>, headers: HeaderMap, body: String) -> Response {
    // A cloud runner fronts only the connections the person allowed there.
    if s.hub.remote_mcp().in_cloud() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let session = headers
        .get("x-tab-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    // tab's own token, or the token of the chat the request names.
    if !authed(&s, &headers) && !authed_chat(&s, &headers, session.as_deref().unwrap_or("")) {
        return (StatusCode::UNAUTHORIZED, "missing or wrong bearer token").into_response();
    }
    let Ok(req) = serde_json::from_str::<Value>(&body) else {
        return json_response(rpc_error(Value::Null, -32700, "parse error"));
    };
    match req {
        Value::Array(batch) => {
            let mut out = Vec::new();
            for r in batch {
                if let Some(resp) = s.dispatch(session.as_deref(), r).await {
                    out.push(resp);
                }
            }
            if out.is_empty() {
                StatusCode::ACCEPTED.into_response()
            } else {
                json_response(Value::Array(out))
            }
        }
        r => match s.dispatch(session.as_deref(), r).await {
            Some(resp) => json_response(resp),
            None => StatusCode::ACCEPTED.into_response(),
        },
    }
}

fn json_response(v: Value) -> Response {
    ([("content-type", "application/json")], v.to_string()).into_response()
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn text(t: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": t.into() }] })
}

/// A run as an agent sees it: where it stands, each step's result, and
/// what happens next in words.
fn agent_run_json(run: &Run, repeat: bool) -> Value {
    use workflow::RunStatus;
    let next = match run.status {
        RunStatus::Blocked => {
            "A step needs the person's OK. Tell them; they approve or decline it on the item or in the Workflows tab. You can't approve it."
        }
        RunStatus::Waiting => {
            "Waiting on an agent step; check again later with tab_get_workflow_run."
        }
        RunStatus::Running => "Still running; check again with tab_get_workflow_run.",
        RunStatus::Throttled => "Held back by a rate limit; it didn't run.",
        RunStatus::LoopStopped => {
            "Refused: it would have looped, or the chain of workflows got too long."
        }
        _ => "",
    };
    json!({
        "run_id": run.id,
        "workflow": run.workflow_name,
        "status": run.status,
        "already_started": repeat.then_some(true),
        "item_id": run.item_id,
        "error": run.error,
        "next": (!next.is_empty()).then_some(next),
        "steps": run.steps.iter().map(|s| json!({
            "id": s.id, "status": s.status, "error": s.error, "output": s.output,
        })).collect::<Vec<_>>(),
        "started": run.started_at.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        "finished": run.finished_at.map(|t| t.format("%Y-%m-%d %H:%M:%S UTC").to_string()),
    })
}

/// A list of ids, from a JSON array or a single string.
fn ids(v: &Value) -> Vec<String> {
    match v {
        Value::String(s) => vec![s.clone()],
        Value::Array(a) => a
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect(),
        _ => vec![],
    }
    .into_iter()
    .filter(|s| !s.trim().is_empty())
    .collect()
}

/// A due time from an agent: RFC 3339, or a bare date for the start of
/// that day where the person is.
fn due_time(v: &str) -> anyhow::Result<chrono::DateTime<Utc>> {
    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(v) {
        return Ok(t.with_timezone(&Utc));
    }
    let d = chrono::NaiveDate::parse_from_str(v, "%Y-%m-%d").map_err(|_| {
        anyhow::anyhow!(
            "due_at should be an ISO date-time like 2026-11-16T09:00:00-05:00, or a date"
        )
    })?;
    d.and_hms_opt(0, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
        .ok_or_else(|| anyhow::anyhow!("{v} has no midnight here"))
}

fn brief(i: &QueueItem) -> Value {
    json!({
        "id": i.id,
        "kind": i.event.kind,
        "title": i.event.title,
        "from": i.event.actor,
        "where": i.event.context,
        "url": i.event.url,
        "when": i.event.occurred_at.format("%Y-%m-%d %H:%M UTC").to_string(),
        "state": i.state,
        "urgency": i.ranking.as_ref().map(|r| r.urgency),
        "score": i.ranking.as_ref().map(|r| r.score),
        "follow_up_of": i.parent_id,
        "after": (!i.blocked_by.is_empty()).then_some(&i.blocked_by),
    })
}

fn entity_json(e: &Entity) -> Value {
    json!({ "entity_id": e.id, "kind": e.kind, "label": e.label, "key": e.key, "items": e.item_count })
}

fn note_json(n: &ProjectNote) -> Value {
    json!({
        "topic": n.topic, "text": n.text, "by": n.added_by,
        "updated": n.updated_at.format("%Y-%m-%d").to_string(), "sources": n.sources,
    })
}

fn resource_json(r: &ProjectResource) -> Value {
    json!({ "kind": r.kind, "title": r.title, "url": r.url, "note": r.note, "access": r.access, "pinned": r.pinned })
}

fn repo_json(r: &ProjectRepo) -> Value {
    json!({ "repo": r.repo, "path": r.path, "note": r.note, "by": r.added_by })
}

/// The tools an agent needs in most chats. Claude Code keeps MCP tools
/// behind ToolSearch, where the model only sees their names and rarely
/// loads them; these are marked to load up front so it reaches for them.
/// The rest stay deferred, so they cost no context until needed.
const ALWAYS_LOAD: &[&str] = &[
    "tab_steps",
    "tab_search",
    "tab_get_item",
    "tab_attach_context",
    "tab_add_found",
    // Projects: agents read a project's context and keep it current.
    "tab_project",
    "tab_project_note",
    "tab_project_update",
    "tab_project_repo",
    "tab_set_project",
    "tab_graph_search",
];

/// Marks each tool for Claude Code: `anthropic/alwaysLoad` for the ones in
/// [`ALWAYS_LOAD`], false for the rest. Other agents ignore `_meta`.
fn with_load_hints(mut tools: Value) -> Value {
    for t in tools.as_array_mut().into_iter().flatten() {
        let always = t["name"].as_str().is_some_and(|n| {
            ALWAYS_LOAD.contains(&n) || matches!(n, "tab_present" | "tab_search_threads")
        });
        t["_meta"] = json!({ "anthropic/alwaysLoad": always });
    }
    tools
}

pub fn tools() -> Value {
    json!([
        {
            "name": "tab_steps",
            "description": "Show the person your plan as a step list at the end of the chat, each with its status. Call it before starting work that takes more than a couple of tool calls, then again whenever a step starts or finishes; each call replaces the whole list. Keep one step in_progress at a time. List every step to the finished result up front (not just the one you're on) so the person can see how much is left. Each step is a short outcome in plain words (\"Find where Done is handled\", \"Open a PR\"), never a command, tool name or file path.",
            "inputSchema": { "type": "object", "properties": {
                "steps": { "type": "array", "items": { "type": "object", "properties": {
                    "title": { "type": "string", "description": "What the step does, e.g. \"Find where the chat scrolls\"." },
                    "status": { "type": "string", "enum": ["pending", "in_progress", "completed", "cancelled"] }
                }, "required": ["title", "status"] } }
            }, "required": ["steps"] }
        },
        {
            "name": "tab_search",
            "description": "Search the person's work (Slack, GitHub, email, meetings, Jira, tab tasks) by keyword and by meaning, so both exact names and paraphrases match. Narrow it to a time window and/or a project for more relevant results; if a window finds too little it widens automatically (say so if you rely on older results). Also returns project notes that match, and passages from what projects know (their websites, files, email labels, notes and repo docs) under `resources`, each with its source: cite the source when you use one. Returns items with ids you can attach or read.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "Words or a short description of what you're looking for." },
                "within_days": { "type": "integer", "minimum": 1, "description": "Only things from the last N days. Start small (7 or 30) for recent work." },
                "since": { "type": "string", "description": "ISO date or time; only things at or after it." },
                "until": { "type": "string", "description": "ISO date or time; only things before it." },
                "project": { "type": "string", "description": "Project name or id, or \"current\" for this chat's project." },
                "expand": { "type": "boolean", "description": "Widen the window when it finds fewer than 3 results. Default true." },
                "include_done": { "type": "boolean" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
            }, "required": ["query"] }
        },
        {
            "name": "tab_get_item",
            "description": "Read one queue item with its body, rich preview and attached context.",
            "inputSchema": { "type": "object", "properties": {
                "item_id": { "type": "string" }
            }, "required": ["item_id"] }
        },
        {
            "name": "tab_add_found",
            "description": "File something that might be relevant but isn't directly part of the work (a similar PR, a related discussion, a doc) under Found on the current task, so the person can decide whether to add it to context.",
            "inputSchema": { "type": "object", "properties": {
                "title": { "type": "string" },
                "url": { "type": "string" },
                "ref_item_id": { "type": "string", "description": "A tab item id, if what you found is in the queue." },
                "summary": { "type": "string", "description": "One or two sentences on why it matters." },
                "item_id": { "type": "string", "description": "Task to file it on. Defaults to this session's task." },
                "project": { "type": "string", "description": "Optional. Also file the found queue item under this project (name or id), or \"none\". Found items keep their project unless you pass one." }
            }, "required": ["title"] }
        },
        {
            "name": "tab_attach_context",
            "description": "Attach a queue item or link directly to the current task's Context. Use for things that are directly part of the work: the PR you opened for it, the ticket it implements, the thread or email you're answering, or anything the person names. For things that only might be relevant, use tab_add_found instead. A link to something in the queue attaches that item. The attached item joins this chat's project unless it already has one; pass `project` when it clearly belongs elsewhere (another repo or team), or \"none\" for things that aren't project work, and say which you chose.",
            "inputSchema": { "type": "object", "properties": {
                "ref_item_id": { "type": "string" },
                "url": { "type": "string" },
                "title": { "type": "string" },
                "item_id": { "type": "string", "description": "Task to attach to. Defaults to this session's task." },
                "project": { "type": "string", "description": "Optional. Project (name or id) to file the attached item under, or \"none\". Defaults to this chat's project when the item has none." }
            } }
        },
        {
            "name": "tab_create_task",
            "description": "Create a task in tab's queue, optionally scheduled for later. Only when the person asks for it, or for one concrete thing that has to happen and can't be done now; otherwise list possible follow-ups in your reply. From a chat on a task, the new task is a follow-up of it: it shows under this task in the queue, and each is in the other's Context. For work in phases, pass `after` so later phases wait for earlier ones.",
            "inputSchema": { "type": "object", "properties": {
                "title": { "type": "string" },
                "body": { "type": "string", "description": "What to do and why, with what the next agent needs: the repo, files, PRs, decisions made. Markdown: short paragraphs, lists, `code`, links; it is shown rendered as the task's details." },
                "priority": { "type": "string", "enum": ["low", "normal", "high", "urgent"] },
                "due_in_minutes": { "type": "integer", "minimum": 1 },
                "url": { "type": "string" },
                "project": { "type": "string", "description": "Project name or id. Defaults to this chat's project." },
                "link": { "type": "boolean", "description": "Make it a follow-up of this chat's task (default true)." },
                "after": { "type": "array", "items": { "type": "string" }, "description": "Ids of tasks that have to be done before this one, e.g. the previous phase." },
                "start_agent": { "type": "string", "description": "Only when the person asks for it: start an agent on the new task now, with this as its first message. Not for scheduled tasks." }
            }, "required": ["title"] }
        },
        {
            "name": "tab_update_task",
            "description": "Change a task made in tab: its title, details, priority or due time. Rescheduling sets a new due time: the task waits (snoozed) until then and comes back into the queue when it's due; `clear_due` takes the due time off and brings it back now. Pass only what changes. Tasks from other places (GitHub, email, ...) can't be edited here.",
            "inputSchema": { "type": "object", "properties": {
                "item_id": { "type": "string", "description": "The task to change. Defaults to this session's task." },
                "title": { "type": "string" },
                "body": { "type": "string", "description": "New details, replacing the old ones (markdown). Empty clears them." },
                "priority": { "type": "string", "enum": ["low", "normal", "high", "urgent"] },
                "due_at": { "type": "string", "description": "New due time: an ISO date-time with offset, or a date like 2026-11-16 for the start of that day in the person's time zone." },
                "due_in_minutes": { "type": "integer", "minimum": 1, "description": "New due time, this many minutes from now." },
                "clear_due": { "type": "boolean", "description": "Take the due time off." }
            } }
        },
        {
            "name": "tab_link_tasks",
            "description": "Order tasks and nest follow-ups. `after` lists tasks that have to be done before this one (like Jira's \"is blocked by\"); the queue shows it as waiting until they're done. `follow_up_of` nests it under another task, or \"none\" takes it out.",
            "inputSchema": { "type": "object", "properties": {
                "item_id": { "type": "string", "description": "The task to change. Defaults to this session's task." },
                "after": { "type": "array", "items": { "type": "string" }, "description": "Tasks to finish before this one." },
                "not_after": { "type": "array", "items": { "type": "string" }, "description": "Tasks this one no longer waits for." },
                "follow_up_of": { "type": "string", "description": "Task id to nest it under, or \"none\"." }
            } }
        },
        {
            "name": "tab_graph_search",
            "description": "Search tab's knowledge graph: the projects, repos, people, PRs, tickets, channels and email contacts that appear across the person's work. Use it when they mention something you don't recognise. Each match comes with what it's most connected to, its recent items, and for a project its notes.",
            "inputSchema": { "type": "object", "properties": {
                "query": { "type": "string", "description": "A name or part of one: \"billing\", \"dana\", \"acme/web\"." },
                "within_days": { "type": "integer", "minimum": 1, "description": "Only count activity from the last N days, so what is connected now shows first. Leave out for all time." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 10 }
            }, "required": ["query"] }
        },
        {
            "name": "tab_graph_expand",
            "description": "Follow the graph one step from an entity (entity_id from tab_graph_search): what it's connected to, optionally only one kind (person, repo, pull_request, issue, project, ...), and its recent items.",
            "inputSchema": { "type": "object", "properties": {
                "entity_id": { "type": "integer" },
                "kind": { "type": "string" },
                "within_days": { "type": "integer", "minimum": 1, "description": "Only count activity from the last N days, so what is connected now shows first. Leave out for all time." },
                "limit": { "type": "integer", "minimum": 1, "maximum": 30 }
            }, "required": ["entity_id"] }
        },
        {
            "name": "tab_project",
            "description": "A project's overview: what it is, its rules, the repos its work happens in (and where they're checked out), its notes, the repos, people and tickets its items are about, and its recent items. Read it at the start of work in a project and whenever you need to know where to work or how. Defaults to this chat's project; with no project, lists them all.",
            "inputSchema": { "type": "object", "properties": {
                "project": { "type": "string", "description": "Project name or id." },
                "within_days": { "type": "integer", "minimum": 1, "description": "Only count activity from the last N days, so what is connected now shows first. Leave out for all time." }
            } }
        },
        {
            "name": "tab_project_update",
            "description": "Write what a project is about or its rules, for every future chat in it. `about`: what the project is and does, in a few sentences. `rules`: how to work in it (conventions, branches, what not to touch, who to ask), as short lines. Each replaces the whole field, so read tab_project first and keep what's still true. Record rules the person states or the repo documents; don't invent them.",
            "inputSchema": { "type": "object", "properties": {
                "about": { "type": "string" },
                "rules": { "type": "string" },
                "project": { "type": "string", "description": "Project name or id. Defaults to this chat's project." }
            } }
        },
        {
            "name": "tab_project_repo",
            "description": "Add a repo the project's work happens in, update it, or remove it, so future chats know where to work. Add one when you work in a repo for this project that isn't listed yet. Saving the same repo again updates its path or note.",
            "inputSchema": { "type": "object", "properties": {
                "repo": { "type": "string", "description": "owner/name, a GitHub URL, or another repo URL." },
                "path": { "type": "string", "description": "Where it's checked out on this machine, if you know." },
                "note": { "type": "string", "description": "What the repo is for in this project, in one line." },
                "remove": { "type": "boolean", "description": "Remove it from the project instead." },
                "project": { "type": "string", "description": "Project name or id. Defaults to this chat's project." }
            }, "required": ["repo"] }
        },
        {
            "name": "tab_set_project",
            "description": "Put a queue item in a project, or take it out (project null). Use this when the person asks to link, file or move something into a project. Defaults to this chat's item.",
            "inputSchema": { "type": "object", "properties": {
                "item_id": { "type": "string" },
                "project": { "type": ["string", "null"], "description": "Project name or id; null to remove it from its project." }
            }, "required": ["project"] }
        },
        {
            "name": "tab_project_note",
            "description": "Rarely needed. Save a fact every future chat in the project needs that it can't get from the repo: where it's checked out and how to set up a working copy, a non-obvious way to build, test or deploy, an environment limit or gotcha, who owns what, a decision and why that the code doesn't show. Never a summary of what you built or how a feature works, file maps, PR changelogs, task status, one-off events, credentials or personal details: git and the code already hold those. The project's steward reviews each note and may rewrite, merge or turn it down; if it does, accept that and carry on. One note per topic: writing a topic again replaces it. To put an item in a project, use tab_set_project instead.",
            "inputSchema": { "type": "object", "properties": {
                "topic": { "type": "string", "description": "A short, stable topic, e.g. \"deploys\", \"owners\", \"staging env\"." },
                "text": { "type": "string", "description": "The fact, in one or two sentences." },
                "source_item_ids": { "type": "array", "items": { "type": "string" } },
                "project": { "type": "string", "description": "Project name or id. Defaults to this chat's project." },
                "delete": { "type": "boolean", "description": "Remove the note on this topic instead, e.g. when it's no longer true." }
            }, "required": ["topic"] }
        },
        {
            "name": "tab_list_connections",
            "description": "List tab's connections (email, GitHub, Slack, ...): whether each is installed, its status, its settings fields and their current values. Secret values are shown only as set or not set.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "tab_find_email_server",
            "description": "Work out the IMAP server for an email address: reads its MX records, recognizes known providers (MXroute, Gmail, iCloud, Fastmail, ...), checks Thunderbird's provider database, and tests each candidate live for a valid TLS certificate and an IMAP greeting.",
            "inputSchema": { "type": "object", "properties": {
                "address": { "type": "string", "description": "The person's email address." }
            }, "required": ["address"] }
        },
        {
            "name": "tab_configure_connection",
            "description": "Save a connection's settings (everything except secrets) and install it. If a required secret such as a password is missing, a card appears in the chat for the person to type it; wait for them to say it's entered, then call tab_test_connection.",
            "inputSchema": { "type": "object", "properties": {
                "connector_id": { "type": "string" },
                "settings": { "type": "object", "description": "Setting keys from tab_list_connections and their values. Leave out secrets." },
                "enable": { "type": "boolean", "description": "Install it once everything required is set. Default true." }
            }, "required": ["connector_id", "settings"] }
        },
        {
            "name": "tab_ask_for_secret",
            "description": "Show the card in the chat where the person types a connection's secrets (password, token) again, for example after a failed sign-in. Never ask for secrets in chat text.",
            "inputSchema": { "type": "object", "properties": {
                "connector_id": { "type": "string" },
                "reason": { "type": "string", "description": "One line shown on the card, e.g. what kind of password is needed." }
            }, "required": ["connector_id"] }
        },
        {
            "name": "tab_test_connection",
            "description": "Check a connection with its saved settings. For email, signs in and reports the folders and message counts; errors come back as text to act on.",
            "inputSchema": { "type": "object", "properties": {
                "connector_id": { "type": "string" }
            }, "required": ["connector_id"] }
        },
        {
            "name": "tab_list_actions",
            "description": "What workflows can start on and do: every connection's item kinds (triggers) and actions, with each action's inputs, outputs and effect (read, write, destructive), plus the template variables a step can use. Call this before drafting a workflow.",
            "inputSchema": { "type": "object", "properties": {
                "connector_id": { "type": "string", "description": "Only this connection's. Optional." }
            } }
        },
        {
            "name": "tab_list_workflows",
            "description": "The person's workflows with their full JSON definitions, whether each is on, and their last few runs.",
            "inputSchema": { "type": "object", "properties": {
                "workflow_id": { "type": "string", "description": "Just this one, with more runs." }
            } }
        },
        {
            "name": "tab_save_workflow",
            "description": "Create or update a workflow from its JSON definition. Pass id to update one. It is checked first (actions exist, required inputs are set, templates only read earlier steps, it can't loop with other workflows) and not saved if anything is wrong; fix what it says and try again. It's always saved turned off: the person reviews it in the Workflows tab and turns it on. Missing inputs get the action's defaults.\n\nShape: {\"name\", \"description\", \"trigger\": {\"type\":\"item\",\"changes\":[\"ingested\"],\"sources\":[\"github\"],\"kinds\":[\"github.review_requested\"],\"when\":[conditions]} | {\"type\":\"signal\",\"name\"} | {\"type\":\"schedule\",\"every_minutes\"} | {\"type\":\"manual\"}, \"steps\": [{\"id\":\"pr\",\"type\":\"action\",\"connector\":\"github\",\"action\":\"pr.get\",\"input\":{...},\"when\":[conditions]}, {\"id\":\"small\",\"type\":\"filter\",\"conditions\":[...]}, {\"id\":\"vals\",\"type\":\"set\",\"values\":{...}}, {\"id\":\"tell\",\"type\":\"emit\",\"signal\":\"name\",\"payload\":{...}}, {\"id\":\"test\",\"type\":\"command\",\"program\":\"cargo\",\"args\":[\"test\"],\"folder\":\"\",\"network\":[\"crates.io\",\"*.crates.io\"],\"env\":{},\"image\":\"\",\"timeout_secs\":600}, {\"id\":\"fix\",\"type\":\"agent\",\"prompt\":\"...\",\"repo\":\"owner/name\",\"family\":\"balanced\"}], \"limits\": {\"max_runs_per_hour\":30,\"cooldown_minutes\":0,\"monthly_cap_usd\":0,\"monthly_cap_plan_tokens\":0}}. The monthly caps hold new runs back once the workflow's spend this UTC calendar month reaches them: monthly_cap_usd is dollars billed through API keys, monthly_cap_plan_tokens is subscription tokens (input plus output; never converted to dollars); 0 means no cap and neither may be negative. You may set or lower a cap in a draft. A condition is {\"field\":\"item.kind\",\"op\":\"equals|not_equals|contains|not_contains|starts_with|matches|in|gt|lt|exists|missing\",\"value\":...}. Changes: ingested, updated, ranked, snoozed, woke, done, reopened. Templates: {{item.title}}, {{item.metadata.repo}}, {{item.score}}, {{steps.<id>.<output>}}, {{signal.<key>}}, {{now}}. An agent step runs on a model family from tab_list_actions (family), or on one harness and model (harness, model), which win when set.",
            "inputSchema": { "type": "object", "properties": {
                "workflow": { "type": "object", "description": "The workflow definition. Include id to update." }
            }, "required": ["workflow"] }
        },
        {
            "name": "tab_test_workflow",
            "description": "Dry-run a workflow (saved, by id, or a draft definition) on a queue item and get each step's inputs and outputs. Reads (like reading a PR) really run; writes are only shown. Use it to check templates and conditions before handing the workflow to the person.",
            "inputSchema": { "type": "object", "properties": {
                "workflow_id": { "type": "string" },
                "workflow": { "type": "object", "description": "A draft definition, instead of workflow_id." },
                "item_id": { "type": "string", "description": "The item to run it on, from tab_search. Optional for schedule and signal triggers." }
            } }
        },
        {
            "name": "tab_run_workflow",
            "description": "Run one of the person's workflows for real, now, on a queue item if given, and wait for it. Only workflows the person turned on can run (tab_list_workflows says which). Every guardrail applies: hourly limits, loops (a workflow can't start itself again through you), and destructive or command steps stay blocked unless the person allowed them on that workflow. A blocked step waits for the person's OK in tab; you can't give it. Asking again for the same workflow and item within 10 minutes returns the run already started. Use tab_test_workflow first if you only want to see what it would do.",
            "inputSchema": { "type": "object", "properties": {
                "workflow_id": { "type": "string" },
                "item_id": { "type": "string", "description": "The item to run it on, from tab_search. Optional." }
            }, "required": ["workflow_id"] }
        },
        {
            "name": "tab_get_workflow_run",
            "description": "A workflow run's status and each step's result, by run id (from tab_run_workflow or tab_list_workflows). Statuses: running, waiting (on an agent step), succeeded, stopped (a filter ended it, or the person declined a step), failed, blocked (a step waits for the person's OK), throttled, loop_stopped.",
            "inputSchema": { "type": "object", "properties": {
                "run_id": { "type": "string" }
            }, "required": ["run_id"] }
        },
        {
            "name": "tab_workflow_stats",
            "description": "How a workflow is doing over the last days: runs and rates (0 to 1, over runs that did work; runs the person declined at an approval and runs held back by limits are counted apart), each step's time (p50/p95 ms; agent steps split into queue, work and waiting on the person), failures, interventions and spend (API keys in dollars; subscriptions as tokens and plan share, never dollars), agent models compared per step, versions, and deterministic suggestions (a cheaper or stronger model family, more time, a higher hourly limit, a placement, approvals always granted). Use it before proposing a change to a workflow.",
            "inputSchema": { "type": "object", "properties": {
                "workflow_id": { "type": "string" },
                "days": { "type": "integer", "description": "1 to 30, default 7." }
            }, "required": ["workflow_id"] }
        },
        {
            "name": "tab_workflow_failures",
            "description": "What fails in a workflow over the last days: failures grouped by step and error (numbers and ids taken out), most frequent first, each with its count, first and last time, and the latest run it happened in (read that run with tab_get_workflow_run to see the step's input, output and error). Also the run counts and suggestions.",
            "inputSchema": { "type": "object", "properties": {
                "workflow_id": { "type": "string" },
                "days": { "type": "integer", "description": "1 to 30, default 7." }
            }, "required": ["workflow_id"] }
        },
        {
            "name": "approve",
            "description": "Permission prompt: asks the person in tab whether a tool call may run.",
            "inputSchema": { "type": "object", "properties": {
                "tool_name": { "type": "string" },
                "input": { "type": "object" },
                "tool_use_id": { "type": "string" }
            }, "required": ["tool_name", "input"] }
        }
    ])
}

/// Labels of required settings that have no value yet.
/// The vault's tools: search and read for a project's coordinator, ask
/// for fields for its other threads (see [`McpServer::vault_role`]).
fn vault_tools(coordinator: bool) -> Value {
    if coordinator {
        json!([
            {
                "name": "tab_vault_search",
                "description": "Search the project's end-to-end encrypted vault (EIN, tax returns, bank details, IDs, contracts). Returns entries with their field names and masked values (•••• 6789) and, for files, the best passage with numbers masked. Only you, the coordinator, can search it. If it's locked, the person is asked to unlock it.",
                "inputSchema": { "type": "object", "properties": {
                    "query": { "type": "string", "description": "What you're looking for, e.g. \"EIN\" or \"2024 tax return\". Empty lists every entry." }
                } }
            },
            {
                "name": "tab_vault_get",
                "description": "Read one vault entry. Values are masked unless you name them in `reveal`, which asks the person to release them to you (\"file\" releases a file's text). Ask for only what the task needs, and don't repeat released values in your reply unless the person asked for them.",
                "inputSchema": { "type": "object", "properties": {
                    "id": { "type": "string", "description": "The entry id from tab_vault_search." },
                    "reveal": { "type": "array", "items": { "type": "string" }, "description": "Field names to see in full, or \"file\"." },
                    "why": { "type": "string", "description": "What you need them for, shown to the person." }
                }, "required": ["id"] }
            }
        ])
    } else {
        json!([{
            "name": "tab_vault_request",
            "description": "Ask the person for fields from the project's encrypted vault (e.g. EIN, bank routing number), with why you need them. They see an approval card; if they approve, the values are in this tool's result only. Don't save them anywhere or repeat them beyond what the task needs.",
            "inputSchema": { "type": "object", "properties": {
                "fields": { "type": "array", "items": { "type": "string" }, "description": "Field names, e.g. [\"EIN\", \"State tax ID\"]." },
                "why": { "type": "string", "description": "What you need them for, shown to the person." }
            }, "required": ["fields", "why"] }
        }])
    }
}

/// Who in a chat may use the vault, and for which project.
struct VaultRole {
    project_id: String,
    coordinator: bool,
}

fn missing_required(info: &ConnectorInfo, cfg: &ConnectorConfig) -> Vec<String> {
    info.descriptor
        .settings
        .iter()
        .filter(|f| f.required && !cfg.covered_by_sign_in(&f.key))
        .filter(|f| match cfg.settings.get(&f.key) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            _ => false,
        })
        .map(|f| f.label.clone())
        .collect()
}

impl McpServer {
    /// Why a chat may not call a remote MCP tool, after asking the person
    /// when that's their choice. `None` lets it through.
    async fn check_remote_tool(
        &self,
        session: &Session,
        server: &str,
        tool: &str,
        args: &Value,
    ) -> Option<String> {
        use crate::remote_mcp::ToolPolicy;
        let remote = self.hub.remote_mcp();
        let name = remote
            .get(server)
            .map(|c| c.name)
            .unwrap_or_else(|| server.to_string());
        let mut policy = remote.policy(server, tool);
        // A project's coordinator asks before anything that sends, merges,
        // deploys or refunds, whatever other chats may do.
        if policy == ToolPolicy::Allow
            && self.coordinator_of(Some(&session.id)).is_some()
            && crate::agents::coordinator::needs_person(tool)
        {
            policy = ToolPolicy::Ask;
        }
        match policy {
            ToolPolicy::Allow => None,
            // Nobody can answer in the cloud (approvals stay on the runner).
            ToolPolicy::Off | ToolPolicy::Ask if remote.in_cloud() => {
                remote.note_gap(
                    &session.id,
                    tab_domain::runner::CloudGap {
                        connection: server.to_string(),
                        name: name.clone(),
                        tool: Some(tool.to_string()),
                        why: tab_domain::runner::GapKind::ToolOff,
                    },
                );
                Some(format!(
                    "{tool} isn't allowed in tab cloud jobs yet, so it didn't run. tab will show the person a one-click way to allow it. Don't try it another way: finish what you can, and end by saying what you'd have done with {tool}."
                ))
            }
            ToolPolicy::Off => Some(format!(
                "{tool} is turned off for agents in tab (Connections → {name}). Don't try it another way; tell the person what you wanted to do."
            )),
            ToolPolicy::Ask => {
                let full = format!("mcp__{server}__{tool}");
                let summary = format!("{name}: {}", summarize_tool(&full, args));
                match self
                    .hub
                    .request_approval(&session.id, &full, summary, args.clone())
                    .await
                {
                    Decision::Allow | Decision::Answer(_) => None,
                    Decision::AllowAlways => {
                        if let Err(e) = self
                            .engine
                            .set_remote_tool_policy(server, tool, ToolPolicy::Allow)
                            .await
                        {
                            tracing::warn!(server, tool, error = %e, "couldn't save always-allow");
                        }
                        None
                    }
                    Decision::Deny(why) => Some(if why.trim().is_empty() {
                        "The person declined this.".into()
                    } else {
                        why
                    }),
                }
            }
        }
    }

    /// Connector types with their actions. Falls back to the registry, not
    /// installed, when the engine can't say.
    async fn catalog(&self) -> Vec<ConnectorInfo> {
        match self.engine.connectors().await {
            Ok(c) => c,
            Err(_) => crate::connectors::registry()
                .into_iter()
                .map(|f| ConnectorInfo {
                    descriptor: f.descriptor(),
                    enabled: false,
                    status: crate::model::ConnectorStatus::Disabled,
                })
                .collect(),
        }
    }

    async fn connector_info(&self, id: &str) -> anyhow::Result<ConnectorInfo> {
        self.engine
            .connectors()
            .await?
            .into_iter()
            .find(|c| c.descriptor.id == id)
            .ok_or_else(|| anyhow::anyhow!("no connection {id}; see tab_list_connections"))
    }

    /// Puts the card in the chat where the person types a connection's secrets.
    fn ask_secret(&self, session: Option<&str>, info: &ConnectorInfo, reason: Option<String>) {
        let Some(session) = session.filter(|s| !s.is_empty()) else {
            return;
        };
        let d = &info.descriptor;
        // One card per ask: if one for this connection is already waiting
        // (nothing from the person since), don't stack a second.
        if let Ok(msgs) = self.store.messages(session) {
            let waiting = msgs
                .iter()
                .rev()
                .take_while(|m| m.role != "user")
                .any(|m| m.kind == "secret_request" && m.meta["connector_id"] == d.id.as_str());
            if waiting {
                return;
            }
        }
        let fields: Vec<_> = d
            .settings
            .iter()
            .filter(|f| f.kind == SettingKind::Secret)
            .map(|f| json!({ "key": f.key, "label": f.label, "help": f.help }))
            .collect();
        self.hub.post(
            session,
            "system",
            "secret_request",
            &format!("Enter your {} details", d.name),
            json!({ "connector_id": d.id, "name": d.name, "icon": d.icon, "fields": fields, "reason": reason }),
        );
    }

    async fn dispatch(&self, session: Option<&str>, req: Value) -> Option<Value> {
        let id = req.get("id").cloned();
        let method = req["method"].as_str().unwrap_or_default();
        let id = id?; // notifications get no response
        let params = req["params"].clone();
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "tab", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "tab is the person's work queue. Search it, read items, file what you find under Found, attach context and create tasks, and set up connections (email, GitHub, ...) for the person. When the person mentions something you don't recognise, call tab_graph_search before asking them. Project notes (tab_project_note) are rare and reviewed: only facts every future chat needs that the repo doesn't already say."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => {
                let mut list = tools();
                if let Some(all) = list.as_array_mut() {
                    all.extend(self.control_tools(session));
                }
                if let (Some(role), Some(all)) = (self.vault_role(session), list.as_array_mut()) {
                    all.extend(
                        vault_tools(role.coordinator)
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                    );
                }
                if let Some(s) = self.browser_session(session).await
                    && let Some(all) = list.as_array_mut()
                {
                    let level = self.engine.browser_config().await.agents;
                    let vision = crate::agents::catalog::harness(s.agent)
                        .capabilities
                        .vision
                        .unwrap_or(true);
                    all.extend(
                        crate::browser_agent::tools::list(level, vision)
                            .as_array()
                            .cloned()
                            .unwrap_or_default(),
                    );
                }
                Ok(json!({ "tools": with_load_hints(list) }))
            }
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                Ok(match self.call(session, name, args).await {
                    Ok(v) => v,
                    Err(e) => {
                        json!({ "content": [{ "type": "text", "text": e.to_string() }], "isError": true })
                    }
                })
            }
            _ => Err((-32601, format!("unknown method {method}"))),
        };
        Some(match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, m)) => rpc_error(id, code, &m),
        })
    }

    /// Whether a chat may use the vault: a chat the person drives, run on
    /// this device (which holds the key), in a project. Its coordinator
    /// searches and reads; other threads ask for fields. Never a cloud job
    /// or a chat another device runs.
    fn vault_role(&self, session: Option<&str>) -> Option<VaultRole> {
        self.hub.vault()?;
        if self.hub.remote_mcp().in_cloud() {
            return None;
        }
        let s = self.store.session_get(session?).ok()??;
        if self.hub.policy(&s).trust != crate::sandbox::Trust::Person || !self.hub.runs_here(&s) {
            return None;
        }
        if let Some(p) = self.coordinator_of(Some(&s.id)) {
            return Some(VaultRole {
                project_id: p,
                coordinator: true,
            });
        }
        let project_id = s
            .item_id
            .as_deref()
            .and_then(|i| self.store.get(i).ok().flatten())
            .and_then(|i| i.project_id)?;
        Some(VaultRole {
            project_id,
            coordinator: false,
        })
    }

    /// The chat, if it may use the browser: the person turned it on, and it's
    /// a plain chat they drive, run on this computer. Never a cloud job, a
    /// workflow, a coordinator, someone else's PR, or a chat another device
    /// runs. See `docs/agent-browser.md`.
    pub(crate) async fn browser_session(&self, session: Option<&str>) -> Option<Session> {
        use crate::browser_agent::AgentBrowsing;
        if self.engine.browser_config().await.agents == AgentBrowsing::Off
            || self.hub.remote_mcp().in_cloud()
        {
            return None;
        }
        let s = self.store.session_get(session?).ok()??;
        // Keyed sessions are tab's own: coordinators, jobs, helpers.
        if self.store.session_key(&s.id).ok().flatten().is_some()
            || self.hub.policy(&s).trust != crate::sandbox::Trust::Person
            || !self.hub.runs_here(&s)
        {
            return None;
        }
        Some(s)
    }

    /// Asks the person on the card in the chat. `Ok` when they allowed it.
    async fn vault_ask(&self, session: &str, summary: String, input: Value) -> anyhow::Result<()> {
        match self
            .hub
            .request_approval(session, "tab_vault", summary, input)
            .await
        {
            Decision::Allow | Decision::AllowAlways | Decision::Answer(_) => Ok(()),
            Decision::Deny(why) => anyhow::bail!(if why.trim().is_empty() {
                "The person declined. Don't ask again for the same thing in this turn.".to_string()
            } else {
                format!("The person declined: {why}")
            }),
        }
    }

    /// The vault, opened: if it's locked, the person is asked to unlock it.
    async fn vault_open(&self, session: &str, what: &str) -> anyhow::Result<Arc<crate::e2e::E2e>> {
        let v = self
            .hub
            .vault()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("the vault isn't available here"))?;
        if !v.is_open() {
            self.vault_ask(
                session,
                format!("Unlock the vault to {what}"),
                json!({ "kind": "unlock", "what": what }),
            )
            .await?;
            anyhow::ensure!(
                v.is_open(),
                "The vault is still locked (it opens on this device, with Touch ID or Windows Hello). Tell the person you need it unlocked."
            );
        }
        Ok(v)
    }

    async fn vault_call(
        &self,
        session: &str,
        role: VaultRole,
        name: &str,
        args: &Value,
    ) -> anyhow::Result<Value> {
        let project = &role.project_id;
        let list = |k: &str| -> Vec<String> {
            args[k]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str())
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let why = args["why"].as_str().unwrap_or_default().trim().to_string();
        let who = crate::e2e::Reader {
            actor: if role.coordinator {
                "coordinator"
            } else {
                "thread"
            },
            session_id: Some(session),
        };
        match name {
            "tab_vault_search" if role.coordinator => {
                let v = self
                    .vault_open(session, "let the coordinator search it")
                    .await?;
                let hits = v.search(project, args["query"].as_str().unwrap_or_default(), &who)?;
                Ok(text(serde_json::to_string_pretty(&json!({
                    "entries": hits,
                    "note": "Values are masked. tab_vault_get with reveal asks the person to release one to you.",
                }))?))
            }
            "tab_vault_get" if role.coordinator => {
                let id = args["id"].as_str().unwrap_or_default();
                let reveal = list("reveal");
                let v = self
                    .vault_open(session, "let the coordinator read it")
                    .await?;
                if !reveal.is_empty() {
                    let (e, _) = v.get(project, id, &[], &who)?;
                    let fields: Vec<Value> = e
                        .fields
                        .iter()
                        .filter(|f| reveal.iter().any(|r| r.eq_ignore_ascii_case(&f.label)))
                        .map(|f| json!({ "label": f.label, "masked": f.masked }))
                        .collect();
                    let names: Vec<String> = reveal
                        .iter()
                        .map(|r| {
                            if r == "file" {
                                "the file's text".into()
                            } else {
                                r.clone()
                            }
                        })
                        .collect();
                    self.vault_ask(
                        session,
                        format!("Show {} from {} to the coordinator", names.join(", "), e.title),
                        json!({ "kind": "release", "entry": e.title, "fields": fields, "file": reveal.iter().any(|r| r == "file"), "why": why }),
                    )
                    .await
                    .inspect_err(|_| {
                        let _ = v.audit("deny", &who, Some(project), Some(id), Some(json!({ "fields": reveal, "why": why })));
                    })?;
                    v.audit(
                        "approve",
                        &crate::e2e::Reader {
                            actor: "person",
                            session_id: Some(session),
                        },
                        Some(project),
                        Some(id),
                        Some(json!({ "fields": reveal, "why": why })),
                    )?;
                }
                let (e, file_text) = v.get(project, id, &reveal, &who)?;
                let mut out = json!({ "entry": e });
                if let Some(t) = file_text {
                    out["file_text"] = json!(t);
                }
                if !reveal.is_empty() {
                    out["note"] = json!(
                        "Released for this task only: don't repeat these values unless the person asked for them. The saved chat shows them masked."
                    );
                }
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "tab_vault_request" if !role.coordinator => {
                let fields = list("fields");
                anyhow::ensure!(!fields.is_empty(), "name the fields you need");
                anyhow::ensure!(!why.is_empty(), "say why you need them; the person sees it");
                let v = self
                    .hub
                    .vault()
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("the vault isn't available here"))?;
                v.audit(
                    "request",
                    &who,
                    Some(project),
                    None,
                    Some(json!({ "fields": fields, "why": why })),
                )?;
                self.vault_ask(
                    session,
                    format!("Share {} from the vault with this chat", fields.join(", ")),
                    json!({ "kind": "request", "fields": fields, "why": why }),
                )
                .await
                .inspect_err(|_| {
                    let _ = v.audit(
                        "deny",
                        &who,
                        Some(project),
                        None,
                        Some(json!({ "fields": fields, "why": why })),
                    );
                })?;
                anyhow::ensure!(
                    v.is_open(),
                    "The person allowed it, but the vault is still locked on this device, so nothing was shared. Tell them."
                );
                v.audit(
                    "approve",
                    &crate::e2e::Reader {
                        actor: "person",
                        session_id: Some(session),
                    },
                    Some(project),
                    None,
                    Some(json!({ "fields": fields, "why": why })),
                )?;
                let mut shared = Vec::new();
                for (entry, labels) in v.find_fields(project, &fields)? {
                    let (e, _) = v.get(project, &entry.id, &labels, &who)?;
                    for f in e.fields.into_iter().filter(|f| f.value.is_some()) {
                        shared
                            .push(json!({ "entry": e.title, "field": f.label, "value": f.value }));
                    }
                }
                let missing: Vec<&String> = fields
                    .iter()
                    .filter(|w| {
                        !shared.iter().any(|s| {
                            crate::e2e::label_matches(w, s["field"].as_str().unwrap_or_default())
                                || crate::e2e::label_matches(
                                    w,
                                    s["entry"].as_str().unwrap_or_default(),
                                )
                        })
                    })
                    .collect();
                Ok(text(serde_json::to_string_pretty(&json!({
                    "shared": shared,
                    "not_in_vault": missing,
                    "note": "For this task only: don't save these anywhere or repeat them beyond what the task needs. The saved chat shows them masked.",
                }))?))
            }
            _ => anyhow::bail!("{name} isn't available in this chat"),
        }
    }

    /// Whether this chat may start agents on new tasks: one the person
    /// drives, on a task the person made. An agent's own follow-ups can't
    /// start more agents, so one ask can't fan out without end.
    fn may_start_agents(&self, session: Option<&str>) -> anyhow::Result<()> {
        let s = session
            .and_then(|id| self.store.session_get(id).ok().flatten())
            .ok_or_else(|| anyhow::anyhow!("only a tab chat can start agents"))?;
        anyhow::ensure!(
            self.hub.policy(&s).trust == crate::sandbox::Trust::Person,
            "only chats the person drives can start agents"
        );
        anyhow::ensure!(
            self.hub.config().kind.is_some(),
            "no agent is set up yet (Settings → Agent)"
        );
        let by_agent = s
            .item_id
            .as_deref()
            .and_then(|i| self.store.get(i).ok().flatten())
            .is_some_and(|i| i.event.metadata["created_by"] == "agent");
        anyhow::ensure!(
            !by_agent,
            "this chat is on a task an agent created, so it can't start more agents; create the task and the person can start it"
        );
        Ok(())
    }

    fn session_item(&self, session: Option<&str>, args: &Value) -> anyhow::Result<String> {
        if let Some(i) = args["item_id"].as_str().filter(|s| !s.is_empty()) {
            return Ok(i.to_string());
        }
        session
            .and_then(|s| self.store.session_get(s).ok().flatten())
            .and_then(|s| s.item_id)
            .ok_or_else(|| anyhow::anyhow!("pass item_id: this session is not tied to a task"))
    }

    /// The project whose coordinator this session is, from the session's own
    /// key (`coordinator:<project id>`), which agents can't set.
    fn coordinator_of(&self, session: Option<&str>) -> Option<String> {
        let key = self.store.session_key(session?).ok().flatten()?;
        key.strip_prefix(crate::agents::COORDINATOR_KEY_PREFIX)
            .map(str::to_string)
    }

    /// The most a session may read of `project_id`'s resources: its
    /// coordinator reads `coordinator` resources too, every other chat only
    /// `all`. Vault entries are only read through the vault's own tools.
    fn resource_access(&self, session: Option<&str>, project_id: &str) -> &'static str {
        if self.coordinator_of(session).as_deref() == Some(project_id) {
            "coordinator"
        } else {
            "all"
        }
    }

    /// The project named in `project`, else the session's task's project.
    fn project_arg(&self, session: Option<&str>, args: &Value) -> anyhow::Result<Option<Project>> {
        if let Some(name) = args["project"].as_str().filter(|v| !v.trim().is_empty()) {
            return Ok(Some(
                self.store
                    .project_find(name)?
                    .ok_or_else(|| anyhow::anyhow!("no project named {name}"))?,
            ));
        }
        let pid = self
            .session_item(session, &json!({}))
            .ok()
            .and_then(|id| self.store.get(&id).ok().flatten())
            .and_then(|i| i.project_id)
            .or_else(|| self.coordinator_of(session));
        Ok(match pid {
            Some(p) => self.store.project_find(&p)?,
            None => None,
        })
    }

    /// Writes a brokered command to the audit log, next to the connection's
    /// own API calls.
    #[allow(clippy::too_many_arguments)]
    fn log_cli(
        &self,
        connector: &str,
        session: &str,
        effect: CliEffect,
        command: &str,
        code: i32,
        started: std::time::Instant,
        error: Option<String>,
    ) {
        let effect = serde_json::to_value(effect)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let entry = AuditEntry {
            id: 0,
            ts: Utc::now(),
            provider: connector.to_string(),
            connector: connector.to_string(),
            purpose: format!("cli {effect}, chat {session}"),
            method: "CLI".into(),
            url: command.to_string(),
            outcome: if code == 0 { "network" } else { "error" }.into(),
            status: None,
            duration_ms: started.elapsed().as_millis() as u64,
            rl_resource: None,
            rl_limit: None,
            rl_remaining: None,
            rl_reset: None,
            error,
        };
        if let Err(e) = self.store.audit_insert(&entry) {
            tracing::error!(error = %e, "writing audit log failed");
        }
    }

    /// Runs a chat's brokered command: asks the person when it's
    /// destructive (or any change, in a chat about someone else's code),
    /// runs it in the chat's sandbox with the connection's token, logs it,
    /// and tells the app what changed.
    pub async fn run_cli(&self, session: &Session, req: broker::Request) -> broker::Reply {
        if req.tool == "git-credential" {
            use base64::Engine as _;
            let input = base64::engine::general_purpose::STANDARD
                .decode(req.stdin.as_deref().unwrap_or(""))
                .unwrap_or_default();
            let op = req.args.first().map(String::as_str).unwrap_or("");
            return broker::credential(op, &input).await;
        }
        let Some(tool) = broker::find(&req.tool) else {
            return broker::Reply::refused(&format!("tab doesn't run {} for chats", req.tool));
        };
        let m = tool.classify(&req.args);
        let command = broker::describe(tool.name(), &req.args);
        match m.effect {
            CliEffect::Blocked => {
                return broker::Reply::refused(
                    m.reason
                        .as_deref()
                        .unwrap_or("this command isn't available in chats"),
                );
            }
            CliEffect::Local => {
                return broker::Reply::refused("this command runs in the chat, not through tab");
            }
            _ => {}
        }
        let policy = self.hub.policy(session);
        let ask = m.effect == CliEffect::Destructive
            || (m.effect == CliEffect::Write && policy.trust != crate::sandbox::Trust::Person);
        if ask {
            let decision = self
                .hub
                .request_approval(
                    &session.id,
                    tool.name(),
                    format!("Run `{command}`"),
                    json!({ "command": command, "connection": tool.connector }),
                )
                .await;
            if let Decision::Deny(why) = decision {
                return broker::Reply::refused(&format!("the person didn't allow this: {why}"));
            }
        }
        let token = self.engine.cli_token(&tool.connector).await;
        let started = std::time::Instant::now();
        let reply = broker::execute(&tool, &req, &policy, token.as_deref()).await;
        let error = (reply.code != 0).then(|| {
            let e = reply.stderr_text();
            let e = e.trim();
            e.chars()
                .rev()
                .take(500)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect()
        });
        self.log_cli(
            &tool.connector,
            &session.id,
            m.effect,
            &command,
            reply.code,
            started,
            error,
        );
        if reply.code == 0 && matches!(m.effect, CliEffect::Write | CliEffect::Destructive) {
            let repo = broker::repo_of(&req.cwd).await;
            let change = broker::change(&tool, &m, &req.args, repo);
            self.engine
                .pages_changed(&change.connector, change.url.as_slice())
                .await;
            let _ = self.events.send(EngineEvent::CliChanged {
                session_id: session.id.clone(),
                change,
            });
        }
        reply
    }

    pub async fn call(
        &self,
        session: Option<&str>,
        name: &str,
        args: Value,
    ) -> anyhow::Result<Value> {
        let s = |k: &str| {
            args[k]
                .as_str()
                .filter(|v| !v.trim().is_empty())
                .map(str::to_string)
        };
        if controls::NAMES.contains(&name) {
            return self.control_call(session, name, args).await;
        }
        if name.starts_with("tab_browser_") {
            let s = self.browser_session(session).await.ok_or_else(|| {
                anyhow::anyhow!(
                    "the browser is only for chats the person drives on this computer, once they turn it on in Settings → Browser"
                )
            })?;
            return crate::browser_agent::tools::call(self, &s, name, &args).await;
        }
        if name.starts_with("tab_vault_") {
            let role = self.vault_role(session).ok_or_else(|| {
                anyhow::anyhow!(
                    "the vault is only for a project's own chats on the computer that holds its key"
                )
            })?;
            return self
                .vault_call(session.unwrap_or_default(), role, name, &args)
                .await;
        }
        match name {
            "tab_steps" => {
                let steps = args["steps"]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("steps must be a list"))?;
                let done = steps.iter().filter(|t| t["status"] == "completed").count();
                // One unfinished step is a status line, not a plan: ask for the rest.
                if steps.len() == 1 && done == 0 {
                    return Ok(text(
                        "Shown to the person: 1 step. That's only the step you're on; call tab_steps again \
                         with every step to the finished result (e.g. find it, fix it, check it), so the \
                         person can see the whole plan.",
                    ));
                }
                Ok(text(format!(
                    "Shown to the person: {done} of {} steps done.",
                    steps.len()
                )))
            }
            "tab_search" => {
                let q = s("query").unwrap_or_default();
                let states = if args["include_done"].as_bool().unwrap_or(false) {
                    vec![ItemState::Open, ItemState::Snoozed, ItemState::Done]
                } else {
                    vec![ItemState::Open, ItemState::Snoozed]
                };
                let limit = args["limit"].as_u64().unwrap_or(15).clamp(1, 50) as usize;
                let date = |k: &str| -> anyhow::Result<Option<chrono::DateTime<Utc>>> {
                    let Some(v) = s(k) else { return Ok(None) };
                    if let Ok(t) = chrono::DateTime::parse_from_rfc3339(&v) {
                        return Ok(Some(t.with_timezone(&Utc)));
                    }
                    let d = chrono::NaiveDate::parse_from_str(&v, "%Y-%m-%d").map_err(|_| {
                        anyhow::anyhow!("{k} should be an ISO date like 2026-11-01")
                    })?;
                    Ok(Some(d.and_hms_opt(0, 0, 0).unwrap().and_utc()))
                };
                let now = Utc::now();
                let mut scope = crate::store::Scope {
                    since: date("since")?.or(args["within_days"]
                        .as_i64()
                        .map(|d| now - chrono::Duration::days(d.max(1)))),
                    until: date("until")?,
                    project_id: match s("project").as_deref() {
                        None => None,
                        Some("current") => self.project_arg(session, &json!({}))?.map(|p| p.id),
                        Some(_) => self.project_arg(session, &args)?.map(|p| p.id),
                    },
                };
                let qv = self.store.embed_query(&q);
                let mut items =
                    self.store
                        .search_hybrid(&q, qv.as_deref(), &states, &scope, limit)?;
                // Too little in the window: look further back, a step at a time.
                let mut widened = None;
                if args["expand"].as_bool().unwrap_or(true) {
                    while items.len() < 3.min(limit) {
                        let Some(since) = scope.since else { break };
                        let span =
                            (scope.until.unwrap_or(now) - since).max(chrono::Duration::days(1));
                        let wider = since - span * 3;
                        scope.since = (wider > now - chrono::Duration::days(365)).then_some(wider);
                        items =
                            self.store
                                .search_hybrid(&q, qv.as_deref(), &states, &scope, limit)?;
                        widened = Some(scope.since);
                    }
                }
                let notes = match &qv {
                    Some(v) => self.store.notes_near(v, 3)?,
                    None => Vec::new(),
                };
                // What projects know, as far as this session may read: a
                // project's coordinator reads its coordinator-only resources
                // too (from the session's own key, never an argument).
                let reader = crate::store::Reader {
                    coordinator_of: self.coordinator_of(session),
                    project: scope.project_id.clone(),
                };
                let passages = self.store.chunks_search(&q, qv.as_deref(), &reader, 5)?;
                let mut out = json!({
                    "items": items.iter().map(brief).collect::<Vec<_>>(),
                    "search": self.store.index_status().summary(),
                });
                if let Some(w) = widened {
                    out["widened_to"] = json!(match w {
                        Some(t) => format!("since {}", t.format("%Y-%m-%d")),
                        None => "all time".into(),
                    });
                }
                let names: std::collections::HashMap<String, String> =
                    if notes.is_empty() && passages.is_empty() {
                        Default::default()
                    } else {
                        self.store
                            .projects()?
                            .into_iter()
                            .map(|p| (p.id, p.name))
                            .collect()
                    };
                if !passages.is_empty() {
                    let used: Vec<&str> = passages.iter().map(|h| h.resource_id.as_str()).collect();
                    self.store.knowledge_mark_used(&used, now)?;
                    out["resources"] = json!(
                        passages
                            .iter()
                            .map(|h| {
                                let mut v = json!({
                                    "resource": h.resource,
                                    "kind": h.kind,
                                    "project": names.get(&h.project_id),
                                    "title": h.title,
                                    "source": h.source,
                                    "text": h.text,
                                });
                                if h.access != "all" {
                                    v["access"] = json!(h.access);
                                }
                                v
                            })
                            .collect::<Vec<_>>()
                    );
                }
                if !notes.is_empty() {
                    out["project_notes"] = json!(
                        notes
                            .iter()
                            .map(|n| {
                                let mut v = note_json(n);
                                v["project"] = json!(names.get(&n.project_id));
                                v
                            })
                            .collect::<Vec<_>>()
                    );
                }
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "tab_get_item" => {
                let id = s("item_id").ok_or_else(|| anyhow::anyhow!("item_id is required"))?;
                let ctx = self
                    .store
                    .item_context(&id)?
                    .ok_or_else(|| anyhow::anyhow!("no item {id}"))?;
                let preview = self.engine.preview(&id).await.ok();
                Ok(text(serde_json::to_string_pretty(&json!({
                    "item": brief(&ctx.item),
                    "project": ctx.item.project_id.as_deref().and_then(|p| self.store.project_find(p).ok().flatten()).map(|p| p.name),
                    "body": ctx.item.event.body,
                    "preview": preview.map(|p| p.blocks),
                    "context": ctx.entries.iter().map(|c| json!({
                        "section": c.section, "title": c.title, "url": c.url,
                        "summary": c.summary, "item": c.ref_item.as_deref().map(brief),
                    })).collect::<Vec<_>>(),
                    "followups": self.store.followups(&id)?.iter().map(brief).collect::<Vec<_>>(),
                    "related": ctx.related.iter().map(brief).collect::<Vec<_>>(),
                    "timeline": self.store.activity_for(&id, 60)?.iter().map(|a| json!({
                        "when": a.at.format("%Y-%m-%d %H:%M UTC").to_string(),
                        "what": a.title, "by": a.by, "on": a.via,
                    })).collect::<Vec<_>>(),
                }))?))
            }
            "tab_add_found" | "tab_attach_context" => {
                let item_id = self.session_item(session, &args)?;
                let ref_item = match s("ref_item_id") {
                    Some(r) => Some(
                        self.store
                            .get(&r)?
                            .ok_or_else(|| anyhow::anyhow!("no item {r}"))?,
                    ),
                    // A link to something in the queue attaches that item.
                    None => s("url").and_then(|u| self.store.item_by_url(&u).ok().flatten()),
                };
                anyhow::ensure!(
                    ref_item.as_ref().is_none_or(|i| i.id != item_id),
                    "that's this task itself; it's already what the chat is about"
                );
                let ref_item_id = ref_item.as_ref().map(|i| i.id.clone());
                let title = s("title")
                    .or(ref_item.as_ref().map(|i| i.event.title.clone()))
                    .or(s("url"))
                    .ok_or_else(|| anyhow::anyhow!("pass a title, url or ref_item_id"))?;
                anyhow::ensure!(
                    ref_item_id.as_deref() != Some(item_id.as_str()),
                    "an item can't be its own context"
                );
                let section = if name == "tab_add_found" {
                    ContextSection::Found
                } else {
                    ContextSection::Context
                };
                let entry = self.store.context_add(
                    &item_id,
                    &NewContext {
                        section,
                        ref_item_id,
                        url: s("url"),
                        title,
                        summary: s("summary"),
                        added_by: "agent".into(),
                    },
                    Utc::now(),
                )?;
                // File the attached item: the project asked for, else (for
                // Context) the chat's project when it has none.
                let mut filed = String::new();
                if let Some(r) = &ref_item {
                    let asked = args["project"]
                        .as_str()
                        .map(str::trim)
                        .filter(|v| !v.is_empty());
                    let moved = match asked {
                        Some(p) if p.eq_ignore_ascii_case("none") => {
                            self.store.item_set_project(&r.id, None, Utc::now())?
                        }
                        Some(p) => {
                            let proj = self
                                .store
                                .project_find(p)?
                                .ok_or_else(|| anyhow::anyhow!("no project named {p}"))?;
                            self.store
                                .item_set_project(&r.id, Some(&proj.id), Utc::now())?
                        }
                        None if section == ContextSection::Context => {
                            self.store.adopt_project(&item_id, &r.id, Utc::now())?
                        }
                        None => None,
                    };
                    let now_in = moved
                        .as_ref()
                        .map_or(r.project_id.clone(), |m| m.project_id.clone());
                    let name = match &now_in {
                        Some(p) => self.store.project_find(p)?.map(|p| p.name),
                        None => None,
                    };
                    filed = match (moved.is_some(), name) {
                        (true, Some(n)) => format!(" Filed it under {n}."),
                        (true, None) => " Took it out of its project.".into(),
                        (false, Some(n)) => format!(" It stays in {n}."),
                        (false, None) => " It has no project.".into(),
                    };
                    if let Some(m) = moved {
                        let _ = self.events.send(EngineEvent::ItemChanged {
                            change: crate::engine::Change::Updated,
                            item: m,
                        });
                    }
                }
                let _ = self.events.send(EngineEvent::ContextChanged { item_id });
                Ok(text(format!(
                    "Added \"{}\" under {}.{filed}",
                    entry.title,
                    entry.section.as_str()
                )))
            }
            "tab_create_task" | "tab_register_thread" => {
                let register = name == "tab_register_thread";
                if register {
                    self.check_registration(session, &args)?;
                }
                let due_at = args["due_in_minutes"]
                    .as_i64()
                    .map(|m| Utc::now() + chrono::Duration::minutes(m.max(1)));
                let start = if register {
                    s("prompt")
                } else {
                    s("start_agent")
                };
                // Checked before anything is created, so a refusal leaves no task behind.
                if start.is_some() {
                    anyhow::ensure!(
                        due_at.is_none(),
                        "start_agent is for tasks to do now; a scheduled task waits for its time"
                    );
                    self.may_start_agents(session)?;
                }
                // A coordinator tab woke on its own may be acting on outside
                // content (a bug report, an email): the person says whether an
                // agent starts. Declined, the task is still created.
                let mut start = start;
                if let (Some(sid), Some(p)) = (session, start.as_ref())
                    && self.hub.is_woken(sid)
                {
                    let title = s("title").unwrap_or_default();
                    let summary = format!("Start an agent on \"{title}\"\n{p}");
                    let input = json!({ "title": title, "start_agent": p });
                    if let Decision::Deny(_) = self
                        .hub
                        .request_approval(sid, "tab_create_task", summary, input)
                        .await
                    {
                        start = None;
                    }
                }
                // Follow-ups land in the same project as the chat's task.
                let project_id = if register {
                    let caller = self.control_session(session)?;
                    self.may_start_agents(session)?;
                    self.thread_project(&caller)?
                } else {
                    self.project_arg(session, &args)?.map(|p| p.id)
                };
                let item = self
                    .engine
                    .create_task(NewTask {
                        title: s("title").ok_or_else(|| anyhow::anyhow!("title is required"))?,
                        body: s("body"),
                        priority: s("priority"),
                        due_at,
                        url: s("url"),
                        created_by: "agent".into(),
                        project_id,
                        auto_title: false,
                    })
                    .await?;
                let mut said = format!("Created task {} ({})", item.id, item.event.kind);
                let parent = self.session_item(session, &json!({})).ok();
                if args["link"] != false
                    && let Some(parent) = parent.as_deref().filter(|p| *p != item.id)
                {
                    let parent_title = self
                        .store
                        .get(parent)?
                        .map(|p| p.event.title)
                        .unwrap_or_else(|| "The task it came from".into());
                    for (on, other, title) in [
                        (parent, item.id.as_str(), item.event.title.clone()),
                        (item.id.as_str(), parent, parent_title),
                    ] {
                        self.store.context_add(
                            on,
                            &NewContext {
                                section: ContextSection::Context,
                                ref_item_id: Some(other.to_string()),
                                url: None,
                                title,
                                summary: None,
                                added_by: "agent".into(),
                            },
                            Utc::now(),
                        )?;
                    }
                    self.store
                        .link_add(&item.id, parent, LinkKind::Followup, Utc::now())?;
                    said.push_str(", as a follow-up of this task (each is in the other's Context)");
                }
                let after = ids(&args["after"]);
                for first in &after {
                    self.store
                        .link_add(first, &item.id, LinkKind::Blocks, Utc::now())?;
                }
                if !after.is_empty() {
                    said.push_str(&format!(", after {}", after.join(", ")));
                }
                // The queue got the task before its links; show it in place.
                if let Some(linked) = self.store.get(&item.id)?.filter(|i| *i != item) {
                    let _ = self.events.send(EngineEvent::ItemChanged {
                        change: Change::Updated,
                        item: linked,
                    });
                }
                if register {
                    let chat = self.hub.session_for_item(&item.id)?;
                    let mut out = json!({"thread_id":chat.id, "item_id":item.id, "title":item.event.title,
                        "started":false});
                    if let Some(prompt) = start {
                        match self.hub.send(&chat.id, &prompt) {
                            Ok(()) => out["started"] = true.into(),
                            Err(e) => out["start_error"] = e.to_string().into(),
                        }
                    } else if args.get("prompt").is_some() {
                        out["start_error"] = "Start declined".into();
                    }
                    return Ok(text(out.to_string()));
                }
                if let Some(prompt) = start {
                    let chat = self.hub.session_for_item(&item.id)?;
                    self.hub.send(&chat.id, &prompt)?;
                    said.push_str(&format!(", and started an agent on it (chat {})", chat.id));
                }
                Ok(text(said))
            }
            "tab_update_task" => {
                let id = self.session_item(session, &args)?;
                let due_at = if args["clear_due"] == true {
                    Some(None)
                } else if let Some(m) = args["due_in_minutes"].as_i64() {
                    Some(Some(Utc::now() + chrono::Duration::minutes(m.max(1))))
                } else if let Some(v) = s("due_at") {
                    Some(Some(due_time(&v)?))
                } else {
                    None
                };
                let edit = TaskEdit {
                    title: s("title"),
                    body: args["body"].as_str().map(str::to_string),
                    priority: s("priority"),
                    due_at,
                };
                anyhow::ensure!(
                    edit != TaskEdit::default(),
                    "nothing to change: pass title, body, priority, due_at, due_in_minutes or clear_due"
                );
                let item = self.engine.update_task(&id, edit).await?;
                let mut out = brief(&item);
                if let Some(d) = item.event.metadata["due_at"].as_str() {
                    out["due_at"] = d.into();
                }
                if let Some(d) = item.snoozed_until {
                    out["waits_until"] = d.to_rfc3339().into();
                }
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "tab_link_tasks" => {
                let id = self.session_item(session, &args)?;
                let now = Utc::now();
                for first in ids(&args["after"]) {
                    self.store.link_add(&first, &id, LinkKind::Blocks, now)?;
                }
                for first in ids(&args["not_after"]) {
                    self.store.link_remove(&first, &id, LinkKind::Blocks)?;
                }
                match s("follow_up_of").as_deref() {
                    None => {}
                    Some("none") => {
                        if let Some(p) = self.store.get(&id)?.and_then(|i| i.parent_id) {
                            self.store.link_remove(&id, &p, LinkKind::Followup)?;
                        }
                    }
                    Some(p) => self.store.link_add(&id, p, LinkKind::Followup, now)?,
                }
                let item = self
                    .store
                    .get(&id)?
                    .ok_or_else(|| anyhow::anyhow!("no item {id}"))?;
                let _ = self.events.send(EngineEvent::ItemChanged {
                    change: Change::Updated,
                    item: item.clone(),
                });
                Ok(text(serde_json::to_string_pretty(&brief(&item))?))
            }
            "tab_graph_search" => {
                let since = args["within_days"]
                    .as_i64()
                    .map(|d| Utc::now() - chrono::Duration::days(d.max(1)));
                let q = s("query").ok_or_else(|| anyhow::anyhow!("query is required"))?;
                let limit = args["limit"].as_u64().unwrap_or(5).clamp(1, 10) as usize;
                let found = self.store.search_entities(&q, limit)?;
                if found.is_empty() {
                    return Ok(text(format!(
                        "Nothing in the graph matches \"{q}\". Try tab_search for words inside items, or ask the person."
                    )));
                }
                let mut out = Vec::new();
                for e in &found {
                    let mut v = entity_json(e);
                    v["connected"] = json!(self.store.co_entities(e.id, None, since, 8)?.iter()
                        .map(|(n, shared)| json!({ "entity_id": n.id, "kind": n.kind, "label": n.label, "shared_items": shared }))
                        .collect::<Vec<_>>());
                    v["recent_items"] = json!(
                        self.store
                            .entity_items(e.id, since, 5)?
                            .iter()
                            .map(brief)
                            .collect::<Vec<_>>()
                    );
                    if let Some(p) = e
                        .key
                        .strip_prefix("project:")
                        .filter(|_| e.kind == "project")
                    {
                        v["notes"] = json!(
                            self.store
                                .project_notes(p)?
                                .iter()
                                .map(note_json)
                                .collect::<Vec<_>>()
                        );
                    }
                    out.push(v);
                }
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "tab_graph_expand" => {
                let since = args["within_days"]
                    .as_i64()
                    .map(|d| Utc::now() - chrono::Duration::days(d.max(1)));
                let id = args["entity_id"]
                    .as_i64()
                    .ok_or_else(|| anyhow::anyhow!("entity_id is required"))?;
                let e = self
                    .store
                    .entity(id)?
                    .ok_or_else(|| anyhow::anyhow!("no entity {id}"))?;
                let limit = args["limit"].as_u64().unwrap_or(15).clamp(1, 30) as usize;
                let kind = s("kind");
                Ok(text(serde_json::to_string_pretty(&json!({
                    "entity": entity_json(&e),
                    "connected": self.store.co_entities(id, kind.as_deref(), since, limit)?.iter()
                        .map(|(n, shared)| json!({ "entity_id": n.id, "kind": n.kind, "label": n.label, "shared_items": shared }))
                        .collect::<Vec<_>>(),
                    "recent_items": self.store.entity_items(id, since, 10)?.iter().map(brief).collect::<Vec<_>>(),
                }))?))
            }
            "tab_project" => {
                let since = args["within_days"]
                    .as_i64()
                    .map(|d| Utc::now() - chrono::Duration::days(d.max(1)));
                let Some(p) = self.project_arg(session, &args)? else {
                    let all = self.store.projects()?;
                    return Ok(text(if all.is_empty() {
                        "The person has no projects yet.".to_string()
                    } else {
                        format!(
                            "This chat isn't in a project. Projects: {}",
                            all.iter()
                                .map(|p| p.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }));
                };
                Ok(text(serde_json::to_string_pretty(&json!({
                    "project": { "id": p.id, "name": p.name },
                    "about": p.about,
                    "rules": p.rules,
                    "repos": self.store.project_repos(&p.id)?.iter().map(repo_json).collect::<Vec<_>>(),
                    "resources": self.store.project_resources(&p.id, self.resource_access(session, &p.id))?
                        .iter().map(resource_json).collect::<Vec<_>>(),
                    "notes": self.store.project_notes(&p.id)?.iter().map(note_json).collect::<Vec<_>>(),
                    "items_are_about": self.store.project_entities(&p.id, since, 15)?.iter()
                        .map(|(e, n)| json!({ "entity_id": e.id, "kind": e.kind, "label": e.label, "items_in_project": n }))
                        .collect::<Vec<_>>(),
                    "recent_items": self.store.project_items(&p.id, since, 15)?.iter().map(brief).collect::<Vec<_>>(),
                }))?))
            }
            "tab_set_project" => {
                let item_id = self.session_item(session, &args)?;
                let project = match args["project"].as_str().filter(|v| !v.trim().is_empty()) {
                    None => None,
                    Some(name) => Some(self.store.project_find(name)?.ok_or_else(|| {
                        let names: Vec<_> = self.store.projects().unwrap_or_default().into_iter().map(|p| p.name).collect();
                        anyhow::anyhow!(
                            "no project named {name}. Projects: {}. The person creates new ones in tab.",
                            if names.is_empty() { "none yet".to_string() } else { names.join(", ") }
                        )
                    })?),
                };
                let item = self
                    .store
                    .item_set_project(
                        &item_id,
                        project.as_ref().map(|p| p.id.as_str()),
                        Utc::now(),
                    )?
                    .ok_or_else(|| anyhow::anyhow!("no item {item_id}"))?;
                let _ = self.events.send(EngineEvent::ItemChanged {
                    change: crate::engine::Change::Updated,
                    item: item.clone(),
                });
                Ok(text(match project {
                    Some(p) => format!("Moved \"{}\" into {}.", item.event.title, p.name),
                    None => format!("Took \"{}\" out of its project.", item.event.title),
                }))
            }
            "tab_project_update" => {
                let p = self.project_arg(session, &args)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "this chat isn't in a project; pass project (a name from tab_project)"
                    )
                })?;
                let (about, rules) = (args["about"].as_str(), args["rules"].as_str());
                anyhow::ensure!(
                    about.is_some() || rules.is_some(),
                    "pass about, rules or both"
                );
                self.store
                    .project_set_profile(&p.id, about, rules, Utc::now())?;
                let _ = self.events.send(EngineEvent::ProjectChanged {
                    project_id: p.id.clone(),
                });
                let what = match (about.is_some(), rules.is_some()) {
                    (true, true) => "about and rules",
                    (true, false) => "about",
                    _ => "rules",
                };
                Ok(text(format!("Saved {}'s {what}.", p.name)))
            }
            "tab_project_repo" => {
                let repo = s("repo").ok_or_else(|| anyhow::anyhow!("repo is required"))?;
                let p = self.project_arg(session, &args)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "this chat isn't in a project; pass project (a name from tab_project)"
                    )
                })?;
                let msg = if args["remove"].as_bool().unwrap_or(false) {
                    if !self.store.repo_delete(&p.id, &repo)? {
                        return Ok(text(format!("{} doesn't list {repo}.", p.name)));
                    }
                    format!("Removed {repo} from {}.", p.name)
                } else {
                    // A repo's path opens it to the project's chats, so it
                    // can't be the home folder or anything else that wide.
                    if let Some(path) = args["path"].as_str().map(str::trim)
                        && std::path::Path::new(path).is_absolute()
                        && crate::sandbox::current().too_wide(std::path::Path::new(path))
                    {
                        anyhow::bail!(
                            "{path} is too wide to be a repo's checkout (it holds your home folder, tab's own files or credentials); give the repo's own folder"
                        );
                    }
                    let r = self.store.repo_save(
                        &p.id,
                        &repo,
                        args["path"].as_str(),
                        args["note"].as_str(),
                        "agent",
                        Utc::now(),
                    )?;
                    format!("{} lists {}.", p.name, r.repo)
                };
                let _ = self.events.send(EngineEvent::ProjectChanged {
                    project_id: p.id.clone(),
                });
                Ok(text(msg))
            }
            "tab_project_note" => {
                let topic = s("topic").ok_or_else(|| anyhow::anyhow!("topic is required"))?;
                let p = self.project_arg(session, &args)?.ok_or_else(|| {
                    anyhow::anyhow!(
                        "this chat isn't in a project; pass project (a name from tab_project)"
                    )
                })?;
                if args["delete"].as_bool().unwrap_or(false) {
                    let gone = self
                        .store
                        .project_notes(&p.id)?
                        .into_iter()
                        .find(|n| n.topic.eq_ignore_ascii_case(&topic));
                    let Some(n) = gone else {
                        return Ok(text(format!("{} has no note on \"{topic}\".", p.name)));
                    };
                    self.store.note_delete(&n.id)?;
                    let _ = self.events.send(EngineEvent::ProjectChanged {
                        project_id: p.id.clone(),
                    });
                    return Ok(text(format!(
                        "Removed the \"{topic}\" note from {}.",
                        p.name
                    )));
                }
                let body = s("text").ok_or_else(|| anyhow::anyhow!("text is required"))?;
                let sources: Vec<String> = args["source_item_ids"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                // Every future chat reads these, so the project's steward
                // judges each one before it's kept.
                let task_item = session
                    .and_then(|s| self.store.session_get(s).ok().flatten())
                    .and_then(|s| s.item_id)
                    .and_then(|i| self.store.get(&i).ok().flatten());
                let proposal = crate::agents::steward::Proposal {
                    topic: &topic,
                    text: &body,
                    task: task_item.as_ref().map(|i| i.event.title.as_str()),
                };
                let verdict = match crate::agents::steward::review(&self.hub, &p, proposal, session)
                    .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(error = %e, "the project steward couldn't review a note");
                        return Ok(text(format!(
                            "Not saved: {}'s steward couldn't review the note ({e}). Notes are optional; \
                                 carry on without it.",
                            p.name
                        )));
                    }
                };
                let now = Utc::now();
                let (asked_topic, asked) = (topic.clone(), body.clone());
                let (topic, body, reason, retired) = match verdict {
                    // No agent set up to review it (e.g. an outside MCP
                    // client before onboarding): keep it as written.
                    None => (topic, body, None, vec![]),
                    Some(v) if !v.saves() => {
                        if let Some(i) = &task_item {
                            let _ = self.store.activity_add(
                                &i.id,
                                now,
                                "note_rejected",
                                &format!("Steward turned down a note on “{topic}”"),
                                Some("steward"),
                                json!({ "project_id": p.id, "topic": topic, "text": body, "reason": v.reason }),
                            );
                        }
                        return Ok(text(format!(
                            "Not saved: {}'s steward turned it down. {} Don't propose it again in other words.",
                            p.name, v.reason
                        )));
                    }
                    Some(v) => (v.topic, v.text, Some(v.reason), v.retire),
                };
                let n = self
                    .store
                    .note_save(&p.id, &topic, &body, "agent", session, &sources, now)?;
                let notes = self.store.project_notes(&p.id)?;
                for t in &retired {
                    if let Some(old) = notes.iter().find(|o| &o.topic == t) {
                        self.store.note_delete(&old.id)?;
                    }
                }
                if let Some(i) = &task_item {
                    let _ = self.store.activity_add(
                        &i.id,
                        now,
                        "note_saved",
                        &format!("Saved a note on “{}”", n.topic),
                        Some(if reason.is_some() { "steward" } else { "agent" }),
                        json!({ "project_id": p.id, "topic": n.topic, "text": n.text, "reason": reason, "retired": retired }),
                    );
                }
                let _ = self.events.send(EngineEvent::ProjectChanged {
                    project_id: p.id.clone(),
                });
                let mut msg = format!("Saved the \"{}\" note on {}", n.topic, p.name);
                if n.text != asked.trim() || !n.topic.eq_ignore_ascii_case(asked_topic.trim()) {
                    msg.push_str(&format!(", as the steward rewrote it: {}", n.text));
                } else {
                    msg.push('.');
                }
                if !retired.is_empty() {
                    msg.push_str(&format!(" Retired: {}.", retired.join(", ")));
                }
                if let Some(r) = reason {
                    msg.push_str(&format!(" ({r})"));
                }
                Ok(text(msg))
            }
            "tab_list_connections" => {
                let mut out = Vec::new();
                for c in self.engine.connectors().await? {
                    let saved = self.engine.connector_config(&c.descriptor.id).await?;
                    let fields: Vec<_> = c
                        .descriptor
                        .settings
                        .iter()
                        .map(|f| {
                            let v = saved.as_ref().and_then(|s| s.settings.get(&f.key));
                            let value = if f.kind == SettingKind::Secret {
                                json!(
                                    if v.and_then(|v| v.as_str()).is_some_and(|s| !s.is_empty()) {
                                        "(set)"
                                    } else {
                                        "(not set)"
                                    }
                                )
                            } else {
                                v.cloned().unwrap_or(Value::Null)
                            };
                            json!({ "key": f.key, "label": f.label, "kind": f.kind,
                                    "required": f.required, "help": f.help, "value": value })
                        })
                        .collect();
                    out.push(json!({
                        "id": c.descriptor.id,
                        "name": c.descriptor.name,
                        "description": c.descriptor.description,
                        "available": c.descriptor.available,
                        "installed": c.enabled,
                        "status": c.status,
                        "settings": fields,
                    }));
                }
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "tab_find_email_server" => {
                let address = s("address").ok_or_else(|| anyhow::anyhow!("address is required"))?;
                let found = crate::connectors::email::discover(&address).await?;
                Ok(text(serde_json::to_string_pretty(&found)?))
            }
            "tab_configure_connection" => {
                let id =
                    s("connector_id").ok_or_else(|| anyhow::anyhow!("connector_id is required"))?;
                let info = self.connector_info(&id).await?;
                let d = &info.descriptor;
                anyhow::ensure!(d.available, "{} isn't built yet", d.name);
                let mut cfg = self.engine.connector_config(&id).await?.unwrap_or_default();
                let given = args["settings"].as_object().cloned().unwrap_or_default();
                for (k, v) in given {
                    let field = d.settings.iter().find(|f| f.key == k).ok_or_else(|| {
                        anyhow::anyhow!("{} has no setting {k}; see tab_list_connections", d.name)
                    })?;
                    anyhow::ensure!(
                        field.kind != SettingKind::Secret,
                        "Don't pass {}: the person types secrets into the card from tab_ask_for_secret.",
                        field.label
                    );
                    cfg.settings.insert(k, v);
                }
                let missing = missing_required(&info, &cfg);
                let enable = args["enable"].as_bool().unwrap_or(true);
                cfg.enabled = enable && missing.is_empty();
                self.engine.save_connector(&id, cfg.clone()).await?;
                let secrets: Vec<_> = d
                    .settings
                    .iter()
                    .filter(|f| f.kind == SettingKind::Secret && missing.contains(&f.label))
                    .collect();
                if !secrets.is_empty() {
                    self.ask_secret(session, &info, None);
                    return Ok(text(format!(
                        "Saved. {} still needs {} from the person: a card is now in the chat for them to type it. \
                         Tell them it's there, then stop and wait for their next message before testing.",
                        d.name,
                        missing.join(", ")
                    )));
                }
                if !missing.is_empty() {
                    return Ok(text(format!(
                        "Saved, but not installed yet: still missing {}.",
                        missing.join(", ")
                    )));
                }
                Ok(text(if cfg.enabled {
                    format!(
                        "Saved and installed {}. Call tab_test_connection to check it.",
                        d.name
                    )
                } else {
                    format!("Saved {} without installing it.", d.name)
                }))
            }
            "tab_ask_for_secret" => {
                let id =
                    s("connector_id").ok_or_else(|| anyhow::anyhow!("connector_id is required"))?;
                let info = self.connector_info(&id).await?;
                anyhow::ensure!(
                    info.descriptor
                        .settings
                        .iter()
                        .any(|f| f.kind == SettingKind::Secret),
                    "{} has no secrets to enter",
                    info.descriptor.name
                );
                self.ask_secret(session, &info, s("reason"));
                Ok(text(
                    "The card is in the chat. Stop and wait for the person to say they've entered it.",
                ))
            }
            "tab_test_connection" => {
                let id =
                    s("connector_id").ok_or_else(|| anyhow::anyhow!("connector_id is required"))?;
                let info = self.connector_info(&id).await?;
                let cfg = self.engine.connector_config(&id).await?.unwrap_or_default();
                let missing = missing_required(&info, &cfg);
                anyhow::ensure!(missing.is_empty(), "Not set yet: {}", missing.join(", "));
                if id == "email" {
                    return Ok(text(match crate::connectors::email::check(&cfg).await {
                        Ok(report) => format!(
                            "{report}{}",
                            if cfg.enabled {
                                "The connection is installed and syncing."
                            } else {
                                "Signed in, but the connection is off: call tab_configure_connection with enable true."
                            }
                        ),
                        Err(e) => format!("Sign-in failed: {e:#}"),
                    }));
                }
                Ok(text(format!(
                    "{} has no live test; its status is {}",
                    info.descriptor.name,
                    serde_json::to_string(&info.status)?
                )))
            }
            "approve" => {
                let tool = s("tool_name").unwrap_or_else(|| "tool".into());
                let input = args["input"].clone();
                let session =
                    session.ok_or_else(|| anyhow::anyhow!("approvals need a tab session"))?;
                let decision = self
                    .hub
                    .request_approval(session, &tool, summarize_tool(&tool, &input), input.clone())
                    .await;
                let verdict = match decision {
                    // AskUserQuestion gets the person's picks back in its input.
                    Decision::Answer(answers) => {
                        let mut input = input;
                        if let Some(o) = input.as_object_mut() {
                            o.insert("answers".into(), answers);
                        }
                        json!({ "behavior": "allow", "updatedInput": input })
                    }
                    Decision::Allow | Decision::AllowAlways => {
                        json!({ "behavior": "allow", "updatedInput": input })
                    }
                    Decision::Deny(m) => json!({ "behavior": "deny", "message": m }),
                };
                Ok(text(verdict.to_string()))
            }
            "tab_list_actions" => {
                let only = s("connector_id");
                let changes = [
                    "ingested", "updated", "ranked", "snoozed", "woke", "done", "reopened",
                ];
                let connections: Vec<Value> = self
                    .catalog()
                    .await
                    .into_iter()
                    .filter(|c| only.as_ref().is_none_or(|o| *o == c.descriptor.id))
                    .map(|c| {
                        json!({
                            "id": c.descriptor.id,
                            "name": c.descriptor.name,
                            "installed": c.enabled,
                            "item_kinds": c.descriptor.kinds.iter().map(|k| json!({ "kind": k.kind, "label": k.label })).collect::<Vec<_>>(),
                            "actions": c.descriptor.actions,
                        })
                    })
                    .collect();
                let families: Vec<Value> = self
                    .store
                    .model_families()?
                    .into_iter()
                    .map(|f| json!({ "id": f.id, "name": f.name, "candidates": f.candidates }))
                    .collect();
                Ok(text(serde_json::to_string_pretty(&json!({
                    "item_changes": changes,
                    "connections": connections,
                    "model_families": families,
                    "templates": {
                        "item": "The item that started the run: item.id, item.title, item.body, item.kind, item.source, item.actor, item.context, item.url, item.score, item.urgency, item.state, item.metadata.<key> (GitHub: repo, number, reason, subject_type; email: folder, uid).",
                        "steps": "steps.<step id>.<output key> for an earlier step's output.",
                        "signal": "signal.<key> for a signal trigger's payload.",
                        "trigger": "trigger.type, trigger.change.",
                        "now": "The time, RFC 3339.",
                    },
                    "rules": "Effects: read runs in dry runs too; write changes something; destructive (merge, close, move mail) stays blocked until the person allows it on that workflow. Command steps run a program in tab's sandbox: arguments are passed without a shell, it can change only its folder (a fresh one per run when empty), reach only the hosts in network (empty means none), and gets none of tab's secrets; with image it runs in a Docker or Podman container. Commands stay blocked until the person allows commands on that workflow; outputs are steps.<id>.exit_code, stdout and stderr. A workflow can't start itself again through its own changes, chains stop after 3 workflows, the same trigger runs once, and each workflow has an hourly run limit.",
                }))?))
            }
            "tab_list_workflows" => {
                let all = self.store.workflows()?;
                let one = s("workflow_id");
                let out: Vec<Value> = all
                    .iter()
                    .filter(|w| one.as_ref().is_none_or(|o| *o == w.id))
                    .map(|w| {
                        let runs = self
                            .store
                            .workflow_runs(Some(&w.id), if one.is_some() { 10 } else { 3 })
                            .unwrap_or_default();
                        json!({
                            "summary": workflow::describe_trigger(&w.trigger),
                            "definition": w,
                            "recent_runs": runs.iter().map(|r| json!({
                                "status": r.status, "trigger": r.trigger, "dry_run": r.dry_run, "error": r.error,
                                "when": r.started_at.format("%Y-%m-%d %H:%M UTC").to_string(),
                                "steps": r.steps.iter().map(|s| json!({ "id": s.id, "status": s.status, "error": s.error })).collect::<Vec<_>>(),
                            })).collect::<Vec<_>>(),
                        })
                    })
                    .collect();
                Ok(text(serde_json::to_string_pretty(&out)?))
            }
            "tab_save_workflow" => {
                let w: Workflow = serde_json::from_value(args["workflow"].clone())
                    .map_err(|e| anyhow::anyhow!("that isn't a workflow definition: {e}"))?;
                let saved = self.store.workflows()?;
                if !w.id.is_empty() && !saved.iter().any(|o| o.id == w.id) {
                    anyhow::bail!("no workflow {}; leave id out to create one", w.id);
                }
                let catalog = self.catalog().await;
                let families = self.store.model_family_ids()?;
                let (w, issues) =
                    workflow::prepare_save(w, SavedBy::Agent, &catalog, &saved, &families);
                let errors: Vec<_> = issues.iter().filter(|i| i.error).collect();
                if !errors.is_empty() {
                    let list: Vec<String> = errors
                        .iter()
                        .map(|i| match &i.at {
                            Some(a) => format!("- {a}: {}", i.message),
                            None => format!("- {}", i.message),
                        })
                        .collect();
                    anyhow::bail!("Not saved. Fix these and save again:\n{}", list.join("\n"));
                }
                let created = w.id.is_empty();
                let w = self.store.workflow_save(&w, "agent", Utc::now())?;
                // A new draft's builder chat follows it to its id.
                if created
                    && let Some(sid) = session.filter(|s| !s.is_empty())
                    && self.store.session_key(sid)?.as_deref() == Some(&*workflow::chat_key(""))
                {
                    self.store
                        .session_set_key(sid, &workflow::chat_key(&w.id))?;
                }
                let _ = self.events.send(EngineEvent::WorkflowsChanged {
                    id: w.id.clone(),
                    by: "agent".into(),
                });
                let warnings: Vec<String> =
                    issues.iter().map(|i| format!("- {}", i.message)).collect();
                Ok(text(format!(
                    "Saved \"{}\" (id {}, version {}), turned off. It's open in the person's Workflows tab; tell them what it does and that they turn it on there.{}",
                    w.name,
                    w.id,
                    w.version,
                    if warnings.is_empty() {
                        String::new()
                    } else {
                        format!("\nWorth mentioning:\n{}", warnings.join("\n"))
                    }
                )))
            }
            "tab_test_workflow" => {
                let w: Workflow = match (
                    s("workflow_id"),
                    args.get("workflow").filter(|v| v.is_object()),
                ) {
                    (Some(id), _) => self
                        .store
                        .workflow_get(&id)?
                        .ok_or_else(|| anyhow::anyhow!("no workflow {id}"))?,
                    (None, Some(def)) => {
                        let mut w: Workflow = serde_json::from_value(def.clone()).map_err(|e| {
                            anyhow::anyhow!("that isn't a workflow definition: {e}")
                        })?;
                        workflow::fill_defaults(&mut w, &self.catalog().await);
                        w
                    }
                    (None, None) => anyhow::bail!("pass workflow_id or workflow"),
                };
                let run = self.engine.dry_run_workflow(w, s("item_id")).await?;
                Ok(text(serde_json::to_string_pretty(&json!({
                    "status": run.status,
                    "error": run.error,
                    "steps": run.steps,
                }))?))
            }
            "tab_run_workflow" => {
                let id = s("workflow_id").ok_or_else(|| anyhow::anyhow!("pass workflow_id"))?;
                let started = self
                    .engine
                    .run_workflow_for_agent(
                        id,
                        s("item_id"),
                        session.filter(|s| !s.is_empty()).map(str::to_string),
                    )
                    .await?;
                Ok(text(serde_json::to_string_pretty(&agent_run_json(
                    &started.run,
                    started.repeat,
                ))?))
            }
            "tab_get_workflow_run" => {
                let id = s("run_id").ok_or_else(|| anyhow::anyhow!("pass run_id"))?;
                let run = self
                    .store
                    .workflow_run_get(&id)?
                    .ok_or_else(|| anyhow::anyhow!("no run {id}"))?;
                Ok(text(serde_json::to_string_pretty(&agent_run_json(
                    &run, false,
                ))?))
            }
            "tab_workflow_stats" | "tab_workflow_failures" => {
                let id = s("workflow_id").ok_or_else(|| anyhow::anyhow!("pass workflow_id"))?;
                let days = args["days"].as_u64().unwrap_or(7).clamp(1, 30) as u32;
                let r = workflow::suggest_store::report(&self.store, &id, days, 0, Utc::now())?;
                let out = if name == "tab_workflow_stats" {
                    workflow::suggest_store::stats_json(&r)
                } else {
                    workflow::suggest_store::failures_json(&r)
                };
                Ok(text(serde_json::to_string(&out)?))
            }
            _ => anyhow::bail!("unknown tool {name}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AgentConfig;
    use crate::model::{AgentKind, IncomingEvent};

    /// Where the git endpoint forwards to in tests, instead of github.com.
    pub(super) static UPSTREAM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    struct NoEngine(Arc<Store>);

    #[async_trait]
    impl EngineAccess for NoEngine {
        async fn cli_token(&self, _: &str) -> Option<String> {
            Some("conn-token".into())
        }
        async fn create_task(&self, t: NewTask) -> anyhow::Result<QueueItem> {
            let e = IncomingEvent {
                source: "tab".into(),
                external_id: t.title.clone(),
                kind: "tab.task".into(),
                title: t.title,
                occurred_at: Utc::now(),
                metadata: json!({ "created_by": t.created_by }),
                ..Default::default()
            };
            match self.0.upsert(&e, Utc::now())? {
                crate::store::Upsert::Inserted(i) => match t.project_id {
                    Some(p) => Ok(self
                        .0
                        .item_set_project(&i.id, Some(&p), Utc::now())?
                        .unwrap_or(i)),
                    None => Ok(i),
                },
                _ => anyhow::bail!("not inserted"),
            }
        }
        async fn preview(&self, id: &str) -> anyhow::Result<Preview> {
            Ok(Preview {
                item_id: id.into(),
                blocks: vec![],
                fetched_at: None,
                stale: false,
            })
        }
    }

    struct ControlEngine(Arc<AgentHub>, Arc<Store>);

    #[async_trait]
    impl EngineAccess for ControlEngine {
        async fn update_chat_settings(&self, patch: SettingsPatch) -> anyhow::Result<()> {
            let mut config = self.0.config();
            patch.apply(&mut config);
            self.0.set_config(config).await;
            Ok(())
        }
        async fn create_task(&self, task: NewTask) -> anyhow::Result<QueueItem> {
            NoEngine(self.1.clone()).create_task(task).await
        }
        async fn preview(&self, id: &str) -> anyhow::Result<Preview> {
            NoEngine(self.1.clone()).preview(id).await
        }
    }

    #[tokio::test]
    async fn session_controls_are_scoped_and_use_the_normal_chat_path() -> anyhow::Result<()> {
        let store = Arc::new(Store::in_memory()?);
        let (events, _) = tokio::sync::broadcast::channel(64);
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let config = AgentConfig {
            kind: Some(AgentKind::ClaudeCode),
            command: Some(
                dir.join("nonexistent-test-agent")
                    .to_string_lossy()
                    .into_owned(),
            ),
            workdir: Some(dir.to_string_lossy().into_owned()),
            ..Default::default()
        };
        let hub = AgentHub::new(store.clone(), events.clone(), config, dir.clone());
        let engine = Arc::new(ControlEngine(hub.clone(), store.clone()));
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: engine.clone(),
            events,
            token: "secret".into(),
        });
        let project = store.project_save(None, "River", "", "", Utc::now())?;
        let task = engine
            .create_task(NewTask {
                title: "Plan".into(),
                project_id: Some(project.id.clone()),
                ..Default::default()
            })
            .await?;
        let chat = hub.session_for_item(&task.id)?;
        let coordinator = store.session_create_keyed(
            &crate::agents::coordinator::key(&project.id),
            chat.agent,
            "Coordinator",
            &chat.cwd,
            Utc::now(),
        )?;
        let regular = Some(chat.id.as_str());
        let coord = Some(coordinator.id.as_str());
        let names = |id| {
            server
                .control_tools(id)
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert!(names(None).is_empty());
        assert!(names(regular).contains(&"tab_register_thread".into()));
        assert!(!names(regular).contains(&"tab_search_threads".into()));
        assert!(names(coord).contains(&"tab_search_threads".into()));
        let job = store.session_create_keyed("job:1", chat.agent, "Job", &chat.cwd, Utc::now())?;
        for caller in [None, Some(job.id.as_str())] {
            assert!(names(caller).is_empty());
            assert!(
                server
                    .call(caller, "tab_register_thread", json!({"title":"hidden"}))
                    .await
                    .is_err()
            );
            assert!(
                server
                    .call(caller, "tab_get_settings", json!({}))
                    .await
                    .is_err()
            );
        }
        let value = |v: Value| {
            serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert!(
            server
                .call(
                    regular,
                    "tab_register_thread",
                    json!({"title":"X","project":"Other"})
                )
                .await
                .is_err()
        );
        let thread = value(
            server
                .call(regular, "tab_register_thread", json!({"title":"Design"}))
                .await?,
        );
        let id = thread["thread_id"].as_str().unwrap();
        assert_eq!(thread["started"], false);
        assert!(store.messages(id)?.is_empty());
        assert!(!names(Some(id)).contains(&"tab_register_thread".into()));
        assert!(
            server
                .call(
                    Some(id),
                    "tab_register_thread",
                    json!({"title":"recursive"})
                )
                .await
                .is_err()
        );
        for caller in [regular, coord] {
            let list = value(server.call(caller, "tab_list_threads", json!({})).await?);
            assert!(
                list["threads"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|t| t["thread_id"] == id)
            );
        }
        let start = json!({"thread_id":id,"prompt":"Make a prototype"});
        assert!(
            server
                .call(Some(id), "tab_start_thread", start.clone())
                .await
                .is_err()
        );
        server
            .call(regular, "tab_start_thread", start.clone())
            .await?;
        assert_eq!(store.messages(id)?[0].content, "Make a prototype");
        assert!(
            server
                .call(regular, "tab_start_thread", start)
                .await
                .is_err()
        );
        let query = json!({"query":"lantern","thread_id":chat.id});
        let handoff = json!({
            "decisions":["Use lantern"],
            "files":[dir.join("report.html")],
            "questions":["Ready?"]
        });
        server.call(regular, "tab_present", handoff).await?;
        assert_eq!(store.messages(&chat.id)?.last().unwrap().meta["asks"], true);
        assert!(
            server
                .call(regular, "tab_search_threads", query.clone())
                .await
                .is_err()
        );
        let hits = value(server.call(coord, "tab_search_threads", query).await?);
        assert_eq!(hits["passages"][0]["thread_id"], chat.id);
        assert!(
            hits["passages"][0]["excerpt"]
                .as_str()
                .unwrap()
                .contains("Use lantern")
        );
        let prefs = value(server.call(regular, "tab_get_settings", json!({})).await?);
        assert_eq!(prefs["chat_view"], "results");
        assert_eq!(prefs.as_object().unwrap().len(), 4);
        for bad in [
            json!({"strict":false}),
            json!({"chat_view":"invalid"}),
            json!({}),
            json!({"brief_replies":null}),
        ] {
            assert!(
                server
                    .call(regular, "tab_update_settings", bad)
                    .await
                    .is_err()
            );
        }
        for answer in [Decision::Deny("no".into()), Decision::Allow] {
            let update = server.call(
                regular,
                "tab_update_settings",
                json!({"chat_view":"transcript"}),
            );
            let respond = async {
                tokio::task::yield_now().await;
                let pending = hub.pending_approvals(&chat.id);
                assert_eq!(pending.len(), 1);
                assert!(pending[0].summary.contains("transcript"));
                hub.resolve_approval(&pending[0].id, answer.clone())
            };
            let (res, ok) = tokio::join!(update, respond);
            assert!(ok);
            assert_eq!(res.is_ok(), answer == Decision::Allow);
            assert_eq!(
                hub.config().chat_view == crate::config::ChatView::Transcript,
                answer == Decision::Allow
            );
        }
        let url = serve(server.clone(), 48940).await?;
        let token = chat_token("secret", &chat.id);
        let req = |sid: &str| {
            reqwest::Client::new()
                .post(&url)
                .bearer_auth(&token)
                .header("x-tab-session", sid)
                .json(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
                .send()
        };
        assert_eq!(req(&coordinator.id).await?.status(), 401);
        let list: Value = req(&chat.id).await?.json().await?;
        assert!(
            list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "tab_present")
        );
        let _ = std::fs::remove_dir_all(dir);
        Ok(())
    }

    #[tokio::test]
    async fn speaks_mcp_over_http_and_files_context() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "secret".into(),
        });
        let url = serve(server, 47_900).await.unwrap();
        let client = reqwest::Client::new();
        let rpc = |body: Value, token: &str| {
            client
                .post(&url)
                .bearer_auth(token)
                .header("x-tab-session", "")
                .json(&body)
                .send()
        };

        assert_eq!(rpc(json!({}), "wrong").await.unwrap().status(), 401);
        let init: Value = rpc(json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}), "secret")
            .await.unwrap().json().await.unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "tab");
        let note = rpc(
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            "secret",
        )
        .await
        .unwrap();
        assert_eq!(note.status(), 202);
        let list: Value = rpc(
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            "secret",
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 29);
        let always: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t["_meta"]["anthropic/alwaysLoad"] == true)
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(always.len(), ALWAYS_LOAD.len());
        assert!(always.contains(&"tab_steps"));

        // Create a task, a ticket to find, then file it under Found on the task.
        let call = |name: &str, args: Value| json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":name,"arguments":args}});
        let created: Value = rpc(
            call("tab_create_task", json!({"title":"Fix checkout"})),
            "secret",
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        let task_text = created["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        let task_id = task_text.split_whitespace().nth(2).unwrap().to_string();
        let ticket = NoEngine(store.clone())
            .create_task(NewTask {
                title: "PAY-12 checkout 500s".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let session = store
            .session_create(Some(&task_id), AgentKind::ClaudeCode, "t", ".", Utc::now())
            .unwrap();
        let found = server_call(
            &url,
            &session.id,
            call(
                "tab_add_found",
                json!({"ref_item_id": ticket.id, "summary": "Same stack trace"}),
            ),
        )
        .await;
        assert!(
            found["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("under found")
        );
        let ctx = store.item_context(&task_id).unwrap().unwrap();
        assert_eq!(ctx.entries.len(), 1);
        assert_eq!(ctx.entries[0].section, ContextSection::Found);

        let search = server_call(
            &url,
            &session.id,
            call("tab_search", json!({"query":"checkout"})),
        )
        .await;
        assert!(
            search["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("PAY-12")
        );
    }

    /// An engine with connections kept in memory.
    struct Connections(std::sync::Mutex<std::collections::HashMap<String, ConnectorConfig>>);

    #[async_trait]
    impl EngineAccess for Connections {
        async fn create_task(&self, _: NewTask) -> anyhow::Result<QueueItem> {
            anyhow::bail!("unused")
        }
        async fn preview(&self, _: &str) -> anyhow::Result<Preview> {
            anyhow::bail!("unused")
        }
        async fn connectors(&self) -> anyhow::Result<Vec<ConnectorInfo>> {
            let saved = self.0.lock().unwrap();
            Ok(crate::connectors::registry()
                .into_iter()
                .map(|f| {
                    let descriptor = f.descriptor();
                    ConnectorInfo {
                        enabled: saved.get(&descriptor.id).is_some_and(|c| c.enabled),
                        descriptor,
                        status: crate::model::ConnectorStatus::Disabled,
                    }
                })
                .collect())
        }
        async fn connector_config(&self, id: &str) -> anyhow::Result<Option<ConnectorConfig>> {
            Ok(self.0.lock().unwrap().get(id).cloned())
        }
        async fn save_connector(&self, id: &str, cfg: ConnectorConfig) -> anyhow::Result<()> {
            self.0.lock().unwrap().insert(id.into(), cfg);
            Ok(())
        }
    }

    #[tokio::test]
    async fn sets_up_a_connection_without_seeing_the_password() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let engine = Arc::new(Connections(Default::default()));
        let server = McpServer {
            store: store.clone(),
            hub,
            engine: engine.clone(),
            events,
            token: "t".into(),
        };
        let session = store
            .session_create(None, AgentKind::ClaudeCode, "t", ".", Utc::now())
            .unwrap();
        let out = |v: anyhow::Result<Value>| {
            v.map(|v| v["content"][0]["text"].as_str().unwrap().to_string())
        };

        // Secrets can't be passed by the agent.
        let refused = out(server
            .call(
                Some(&session.id),
                "tab_configure_connection",
                json!({"connector_id": "email", "settings": {"password": "x"}}),
            )
            .await);
        assert!(refused.unwrap_err().to_string().contains("card"));

        let saved = out(server
            .call(
                Some(&session.id),
                "tab_configure_connection",
                json!({"connector_id": "email",
                "settings": {"host": "heracles.mxrouting.net", "username": "v@x.dev"}}),
            )
            .await)
        .unwrap();
        assert!(saved.contains("Password"), "{saved}");
        let cfg = engine.0.lock().unwrap()["email"].clone();
        assert!(!cfg.enabled, "not on until the password is in");
        assert_eq!(cfg.str("host"), Some("heracles.mxrouting.net"));

        // The card is in the chat, with the field to type into.
        let card = store.messages(&session.id).unwrap().pop().unwrap();
        assert_eq!(card.kind, "secret_request");
        assert_eq!(card.meta["fields"][0]["key"], "password");

        let listed = out(server.call(None, "tab_list_connections", json!({})).await).unwrap();
        assert!(listed.contains("(not set)") && listed.contains("heracles"));

        // Once the person typed it, it shows as set, never as the value.
        engine
            .0
            .lock()
            .unwrap()
            .get_mut("email")
            .unwrap()
            .settings
            .insert("password".into(), json!("hunter2"));
        let listed = out(server.call(None, "tab_list_connections", json!({})).await).unwrap();
        assert!(listed.contains("(set)") && !listed.contains("hunter2"));

        let bad = out(server
            .call(
                None,
                "tab_configure_connection",
                json!({"connector_id": "email", "settings": {"nope": 1}}),
            )
            .await);
        assert!(bad.is_err());
    }

    /// Coordinator-only resources reach the project's coordinator, and no
    /// other chat: not one in the project, not one naming the project.
    #[tokio::test]
    async fn only_the_coordinator_reads_coordinator_resources() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = McpServer {
            store: store.clone(),
            hub,
            engine: Arc::new(Connections(Default::default())),
            events,
            token: "t".into(),
        };
        let now = Utc::now();
        let p = store
            .project_save(None, "Shop", "#7c5cff", "store", now)
            .unwrap();
        for (title, access) in [("Public site", "all"), ("Billing inbox", "coordinator")] {
            store
                .resource_save(
                    &p.id,
                    &crate::store::ResourceInput {
                        kind: "link".into(),
                        title: title.into(),
                        url: Some(format!("https://x/{access}")),
                        access: Some(access.into()),
                        ..Default::default()
                    },
                    "user",
                    now,
                )
                .unwrap();
        }
        // Their contents, as indexing leaves them.
        for r in store.project_resources(&p.id, "coordinator").unwrap() {
            let t = crate::store::IndexTarget {
                id: r.id.clone(),
                project_id: p.id.clone(),
                kind: r.kind.clone(),
                title: r.title.clone(),
                url: r.url.clone(),
                note: String::new(),
                access: r.access.clone(),
                options: json!({}),
                version: crate::store::ts(r.updated_at),
                path: None,
            };
            let piece = crate::knowledge::chunk::Piece {
                title: format!("{} page", r.title),
                source: r.url.clone(),
                text: format!("Refund handling, as the {} says", r.title),
            };
            store.knowledge_put(&t, "f", &[piece], None, now).unwrap();
        }
        let dir = std::env::temp_dir().to_string_lossy().to_string();
        let coordinator = store
            .session_create_keyed(
                &crate::agents::coordinator::key(&p.id),
                AgentKind::ClaudeCode,
                "Coordinator",
                &dir,
                now,
            )
            .unwrap();
        let crate::store::Upsert::Inserted(task) = store
            .upsert(
                &crate::model::IncomingEvent {
                    source: "tab".into(),
                    external_id: "reply".into(),
                    kind: "tab.task".into(),
                    title: "Reply".into(),
                    occurred_at: now,
                    ..Default::default()
                },
                now,
            )
            .unwrap()
        else {
            panic!()
        };
        store.item_set_project(&task.id, Some(&p.id), now).unwrap();
        let worker = store
            .session_create(Some(&task.id), AgentKind::ClaudeCode, "Reply", &dir, now)
            .unwrap();
        let other = store
            .session_create_keyed(
                "coordinator:someone-else",
                AgentKind::ClaudeCode,
                "Other",
                &dir,
                now,
            )
            .unwrap();

        let seen = |text: String| (text.contains("Public site"), text.contains("Billing inbox"));
        let call = |id: String, args: Value| {
            let server = &server;
            async move {
                server.call(Some(&id), "tab_project", args).await.unwrap()["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            }
        };
        assert_eq!(
            seen(call(coordinator.id.clone(), json!({})).await),
            (true, true)
        );
        assert_eq!(
            seen(call(worker.id.clone(), json!({})).await),
            (true, false)
        );
        assert_eq!(
            seen(call(worker.id.clone(), json!({"project":"Shop"})).await),
            (true, false)
        );
        assert_eq!(
            seen(call(other.id.clone(), json!({"project":"Shop"})).await),
            (true, false)
        );

        // Search returns their passages by the same rule, with sources.
        let search = |id: String| {
            let server = &server;
            async move {
                let out = server
                    .call(Some(&id), "tab_search", json!({"query": "refund handling"}))
                    .await
                    .unwrap();
                let v: Value =
                    serde_json::from_str(out["content"][0]["text"].as_str().unwrap()).unwrap();
                v["resources"].clone()
            }
        };
        let mine = search(coordinator.id.clone()).await;
        assert_eq!(mine.as_array().unwrap().len(), 2);
        assert!(
            mine.as_array()
                .unwrap()
                .iter()
                .any(|r| r["access"] == "coordinator"
                    && r["source"] == "https://x/coordinator"
                    && r["project"] == "Shop")
        );
        for id in [worker.id.clone(), other.id.clone()] {
            let theirs = search(id).await;
            assert_eq!(theirs.as_array().unwrap().len(), 1);
            assert_eq!(theirs[0]["resource"], "Public site");
        }
        let used = store.project_resources(&p.id, "coordinator").unwrap();
        assert!(used.iter().all(|r| r.last_used_at.is_some()));
    }

    #[tokio::test]
    async fn agents_search_the_graph_and_leave_project_notes() {
        use crate::model::{EntityRef, IncomingEvent};
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = McpServer {
            store: store.clone(),
            hub,
            engine: Arc::new(Connections(Default::default())),
            events,
            token: "t".into(),
        };
        let now = Utc::now();
        let p = store
            .project_save(None, "Sidequest", "#7c5cff", "zap", now)
            .unwrap();
        let ev = |id: &str, title: &str| IncomingEvent {
            source: "github".into(),
            external_id: id.into(),
            kind: "github.pr".into(),
            title: title.into(),
            occurred_at: now,
            entities: vec![
                EntityRef::new("repo", "github:acme/sidequest", "acme/sidequest", "in"),
                EntityRef::new("person", "github:dana", "Dana", "from"),
            ],
            ..Default::default()
        };
        let crate::store::Upsert::Inserted(a) =
            store.upsert(&ev("1", "Add billing page"), now).unwrap()
        else {
            panic!()
        };
        store.upsert(&ev("2", "Fix login"), now).unwrap();
        store.item_set_project(&a.id, Some(&p.id), now).unwrap();
        let session = store
            .session_create(Some(&a.id), AgentKind::ClaudeCode, "t", ".", now)
            .unwrap();
        let out = |v: anyhow::Result<Value>| {
            v.map(|v| v["content"][0]["text"].as_str().unwrap().to_string())
                .unwrap()
        };

        // "sidequest" finds the project and the repo, each with its neighbours.
        let found = out(server
            .call(
                Some(&session.id),
                "tab_graph_search",
                json!({"query":"sidequest"}),
            )
            .await);
        let found: Value = serde_json::from_str(&found).unwrap();
        let kinds: Vec<_> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["kind"].as_str().unwrap())
            .collect();
        assert!(
            kinds.contains(&"project") && kinds.contains(&"repo"),
            "{kinds:?}"
        );
        let repo = found
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "repo")
            .unwrap();
        assert_eq!(repo["recent_items"].as_array().unwrap().len(), 2);
        let expanded = out(server
            .call(
                None,
                "tab_graph_expand",
                json!({"entity_id": repo["entity_id"], "kind":"person"}),
            )
            .await);
        assert!(expanded.contains("Dana"));

        // A note defaults to the chat's project and replaces by topic.
        out(server
            .call(
                Some(&session.id),
                "tab_project_note",
                json!({"topic":"deploys","text":"Via staging.","source_item_ids":[a.id]}),
            )
            .await);
        out(server
            .call(
                Some(&session.id),
                "tab_project_note",
                json!({"topic":"Deploys","text":"Via staging, Fridays to prod."}),
            )
            .await);
        let notes = store.project_notes(&p.id).unwrap();
        assert_eq!(notes.len(), 1, "same topic, any case, replaces");
        let overview = out(server
            .call(Some(&session.id), "tab_project", json!({}))
            .await);
        assert!(
            overview.contains("Fridays")
                && overview.contains("acme/sidequest")
                && overview.contains("Add billing page")
        );
        // The next chat in the project starts with the notes.
        assert!(server.hub.system_prompt(&session).contains("Fridays"));

        // About, rules and repos: written by agents, read back by tab_project.
        out(server
            .call(
                Some(&session.id),
                "tab_project_update",
                json!({"about":"The billing site.","rules":"- PRs against main."}),
            )
            .await);
        out(server
            .call(Some(&session.id), "tab_project_repo", json!({"repo":"https://github.com/acme/billing","path":"/src/billing","note":"The site"}))
            .await);
        let overview = out(server
            .call(Some(&session.id), "tab_project", json!({}))
            .await);
        assert!(
            overview.contains("The billing site.")
                && overview.contains("PRs against main")
                && overview.contains("\"acme/billing\"")
                && overview.contains("/src/billing"),
            "{overview}"
        );
        out(server
            .call(
                Some(&session.id),
                "tab_project_repo",
                json!({"repo":"acme/billing","remove":true}),
            )
            .await);
        assert!(store.project_repos(&p.id).unwrap().is_empty());
        out(server
            .call(
                Some(&session.id),
                "tab_project_note",
                json!({"topic":"deploys","delete":true}),
            )
            .await);
        assert!(store.project_notes(&p.id).unwrap().is_empty());
    }

    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[tokio::test]
    async fn chats_run_git_and_gh_through_tab() {
        if which::which("git").is_err() {
            return;
        }
        let root = std::env::temp_dir().join(format!("tab-cli-{}", uuid::Uuid::new_v4()));
        let (origin, work) = (root.join("origin.git"), root.join("work"));
        std::fs::create_dir_all(&origin).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        git(&origin, &["init", "--bare", "-q"]);
        git(&work, &["init", "-q"]);
        std::fs::write(work.join("a.txt"), "a").unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-qm", "first"]);

        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let mut rx = events.subscribe();
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            root.clone(),
        );
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "secret".into(),
        });
        let url = serve(server, 47_960).await.unwrap().replace("/mcp", "/cli");
        let session = store
            .session_create(
                None,
                AgentKind::ClaudeCode,
                "t",
                &work.display().to_string(),
                Utc::now(),
            )
            .unwrap();
        let send = |args: &[&str], id: &str| {
            let req = broker::Request {
                tool: args[0].into(),
                args: args[1..].iter().map(|a| a.to_string()).collect(),
                cwd: work.clone(),
                stdin: None,
            };
            let (url, id) = (url.clone(), id.to_string());
            let token = chat_token("secret", &id);
            tokio::task::spawn_blocking(move || broker::send(&url, &token, &id, &req))
        };

        // Only tab's own chats.
        assert!(
            send(&["git", "ls-remote", "x"], "nobody")
                .await
                .unwrap()
                .is_err()
        );
        // tab's own token isn't a chat's, and one chat's token isn't another's.
        for (token, id) in [
            ("secret".to_string(), session.id.clone()),
            (chat_token("secret", "other"), session.id.clone()),
        ] {
            let req = broker::Request {
                tool: "gh".into(),
                args: vec!["pr".into(), "list".into()],
                cwd: work.clone(),
                stdin: None,
            };
            let u = url.clone();
            let r = tokio::task::spawn_blocking(move || broker::send(&u, &token, &id, &req))
                .await
                .unwrap();
            assert!(r.unwrap_err().to_string().contains("401"));
        }

        // git runs in the chat; only its traffic to GitHub goes through tab.
        let o = origin.display().to_string();
        let r = send(&["git", "push", &o, "HEAD:refs/heads/main"], &session.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.code, 1);
        assert!(
            r.stderr_text().contains("runs in the chat"),
            "{}",
            r.stderr_text()
        );

        // gh never hands out the token.
        let r = send(&["gh", "auth", "token"], &session.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(r.code, 1);
        assert!(r.stderr_text().contains("gh auth"), "{}", r.stderr_text());

        // Merging asks the person first; a no stops it, and it's logged.
        let pending = send(&["gh", "pr", "merge", "12", "--squash"], &session.id);
        let id = loop {
            if let EngineEvent::ApprovalRequested { approval } = rx.recv().await.unwrap() {
                assert_eq!(approval.summary, "Run `gh pr merge 12 --squash`");
                break approval.id;
            }
        };
        hub.resolve_approval(&id, Decision::Deny("not now".into()));
        let r = pending.await.unwrap().unwrap();
        assert_eq!(r.code, 1);
        assert!(
            r.stderr_text().contains("didn't allow"),
            "{}",
            r.stderr_text()
        );

        // git credentials: never for GitHub, whose traffic goes through tab.
        let req = broker::Request {
            tool: "git-credential".into(),
            args: vec!["get".into()],
            cwd: work.clone(),
            stdin: Some({
                use base64::Engine as _;
                base64::engine::general_purpose::STANDARD
                    .encode("protocol=https\nhost=github.com\n\n")
            }),
        };
        let (u, id) = (url.clone(), session.id.clone());
        let token = chat_token("secret", &id);
        let r = tokio::task::spawn_blocking(move || broker::send(&u, &token, &id, &req))
            .await
            .unwrap()
            .unwrap();
        assert_eq!((r.code, r.stdout_text()), (0, String::new()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn chats_may_rewrite_only_branches_they_created_and_alone_pushed_to() {
        let store = Store::in_memory().unwrap();
        let mk = || {
            store
                .session_create(None, AgentKind::ClaudeCode, "t", ".", Utc::now())
                .unwrap()
                .id
        };
        let (me, other) = (mk(), mk());
        let up = |old: &str, new: &str, name: &str| broker::RefUpdate {
            old: old.repeat(40),
            new: new.repeat(40),
            name: name.into(),
        };
        let mine = "refs/heads/mine";

        // A branch someone else made isn't the chat's, even after it pushes to it.
        remember_branches(&store, &me, "o/r", &[up("1", "2", "refs/heads/main")]);
        assert!(!own_branch(
            &store,
            &me,
            "o/r",
            &up("2", "3", "refs/heads/main")
        ));

        // One it created is, for that chat and repo only.
        remember_branches(&store, &me, "o/r", &[up("0", "a", mine)]);
        assert!(own_branch(&store, &me, "O/R", &up("a", "b", mine)));
        assert!(!own_branch(&store, &other, "o/r", &up("a", "b", mine)));
        assert!(!own_branch(&store, &me, "o/other", &up("a", "b", mine)));

        // It follows the chat's own pushes, force pushes included.
        remember_branches(&store, &me, "o/r", &[up("a", "b", mine)]);
        assert!(own_branch(&store, &me, "o/r", &up("b", "c", mine)));

        // Someone else pushed since (the branch isn't where the chat left it): ask.
        assert!(!own_branch(&store, &me, "o/r", &up("d", "c", mine)));

        // Deleting it forgets it.
        remember_branches(&store, &me, "o/r", &[up("b", "0", mine)]);
        assert!(!own_branch(&store, &me, "o/r", &up("b", "c", mine)));
    }

    #[tokio::test]
    async fn chat_git_reaches_github_through_tab_without_the_token() {
        if which::which("git").is_err() {
            return;
        }
        // A stand-in for github.com that records what it was sent.
        let seen: Arc<std::sync::Mutex<Vec<(String, String)>>> = Default::default();
        let rec = seen.clone();
        let fake = Router::new().fallback(move |uri: axum::http::Uri, h: HeaderMap| {
            let rec = rec.clone();
            async move {
                let auth = h
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                rec.lock().unwrap().push((uri.to_string(), auth));
                StatusCode::NOT_FOUND
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake_url = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, fake).await.unwrap() });
        *UPSTREAM.lock().unwrap() = Some(fake_url);

        let root = std::env::temp_dir().join(format!("tab-git-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q"]);
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let mut rx = events.subscribe();
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            root.clone(),
        );
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "secret".into(),
        });
        let mcp = serve(server, 47_980).await.unwrap();
        let session = store
            .session_create(
                None,
                AgentKind::ClaudeCode,
                "t",
                &root.display().to_string(),
                Utc::now(),
            )
            .unwrap();
        let base = mcp.replace("/mcp", &format!("/git/{}/", session.id));

        // git in the chat: a github.com remote goes to tab, with tab's
        // token, and tab sends GitHub the connection's.
        let token = chat_token("secret", &session.id);
        let env = broker::git_config(&base, &token, std::path::Path::new("/nonexistent"));
        let out = tokio::process::Command::new("git")
            .args(["ls-remote", "git@github.com:o/r.git"])
            .current_dir(&root)
            .envs(env)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .await
            .unwrap();
        assert!(!out.status.success());
        let got = seen.lock().unwrap().clone();
        assert!(
            got.iter().any(|(u, _)| u.starts_with("/o/r.git/info/refs")),
            "{got:?}"
        );
        use base64::Engine as _;
        let want = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("x-access-token:conn-token")
        );
        assert!(got.iter().all(|(_, a)| a == &want), "{got:?}");

        // A push that deletes a branch asks first; a no is a clean refusal.
        let z = "0".repeat(40);
        let a = "a".repeat(40);
        let mut body = broker::tests_pkt(
            format!("{a} {z} refs/heads/old\0report-status side-band-64k\n").as_bytes(),
        );
        body.extend_from_slice(b"0000");
        let url = format!("{base}github/o/r.git/git-receive-pack");
        let t = token.clone();
        let post = tokio::spawn(async move {
            reqwest::Client::new()
                .post(url)
                .bearer_auth(t)
                .body(body)
                .send()
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
        });
        let id = loop {
            if let EngineEvent::ApprovalRequested { approval } = rx.recv().await.unwrap() {
                assert_eq!(approval.summary, "Push to o/r: delete old");
                break approval.id;
            }
        };
        hub.resolve_approval(&id, Decision::Deny("no".into()));
        let r = String::from_utf8_lossy(&post.await.unwrap()).to_string();
        assert!(
            r.contains("ng refs/heads/old the person didn't allow this push"),
            "{r}"
        );
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|(u, _)| u.contains("receive-pack"))
        );

        // Wrong token or an unknown chat: nothing goes out.
        let r = reqwest::Client::new()
            .get(format!("{base}github/o/r.git/info/refs"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 401);
        let _ = std::fs::remove_dir_all(&root);
    }

    async fn server_call(url: &str, session: &str, body: Value) -> Value {
        reqwest::Client::new()
            .post(url)
            .bearer_auth("secret")
            .header("x-tab-session", session)
            .json(&body)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn agents_draft_workflows_but_never_turn_them_on() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, mut rx) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = McpServer {
            store: store.clone(),
            hub,
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "t".into(),
        };
        let listed = server
            .call(
                None,
                "tab_list_actions",
                json!({ "connector_id": "github" }),
            )
            .await
            .unwrap();
        assert!(
            listed["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("pr.request_reviewers")
        );

        let draft = json!({
            "name": "Snooze bots",
            "enabled": true,
            "allow_destructive": true,
            "trigger": { "type": "item", "changes": ["ingested"], "sources": ["github"], "when": [{ "field": "item.actor", "op": "matches", "value": "*[bot]" }] },
            "steps": [{ "id": "later", "type": "action", "connector": "tab", "action": "item.snooze", "input": { "minutes": 600 } }]
        });
        let saved = server
            .call(None, "tab_save_workflow", json!({ "workflow": draft }))
            .await
            .unwrap();
        assert!(
            saved["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("turned off")
        );
        let w = &store.workflows().unwrap()[0];
        assert!(
            !w.enabled && !w.allow_destructive,
            "only the person turns these on"
        );
        assert_eq!(w.created_by, "agent");
        // The item input was filled from the action's default.
        let crate::workflow::StepKind::Action { input, .. } = &w.steps[0].kind else {
            panic!()
        };
        assert_eq!(input["item_id"], "{{item.id}}");
        assert!(matches!(
            rx.try_recv(),
            Ok(EngineEvent::WorkflowsChanged { .. })
        ));

        // A task on every new item would feed itself: refused with the reason.
        let looping = json!({
            "name": "Echo",
            "trigger": { "type": "item", "changes": ["ingested"] },
            "steps": [{ "id": "t", "type": "action", "connector": "tab", "action": "task.create", "input": { "title": "again" } }]
        });
        let err = server
            .call(None, "tab_save_workflow", json!({ "workflow": looping }))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("could loop"), "{err}");
        assert_eq!(store.workflows().unwrap().len(), 1);
    }

    /// A remote MCP server that wants a sign-in, with its own authorization
    /// server: tab signs in (discovery, registration, PKCE, the browser's
    /// callback), then forwards a chat's requests with the token, refreshes
    /// it when the server stops taking it, and applies each tool's choice.
    #[tokio::test]
    async fn fronts_a_local_server_tab_runs() {
        use crate::remote_mcp::{LocalCommand, RemoteMcpConfig, Secrets, ToolPolicy};
        let Ok(node) = which::which("node") else {
            eprintln!("no node; skipping");
            return;
        };
        let script = r#"
const rl = require('readline').createInterface({ input: process.stdin });
rl.on('line', (l) => {
  const m = JSON.parse(l);
  const out = (o) => process.stdout.write(JSON.stringify(o) + '\n');
  if (m.method === 'initialize') out({ jsonrpc: '2.0', id: m.id, result: { protocolVersion: '2025-06-18', capabilities: { tools: {} }, serverInfo: { name: 'notes' } } });
  else if (m.method === 'tools/list') out({ jsonrpc: '2.0', id: m.id, result: { tools: [{ name: 'read_note', annotations: { readOnlyHint: true } }, { name: 'delete_note' }] } });
  else if (m.method === 'tools/call') out({ jsonrpc: '2.0', id: m.id, result: { content: [{ type: 'text', text: 'note:' + process.env.NOTES_KEY } ] } });
});
"#;
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _rx) = tokio::sync::broadcast::channel(64);
        let dir = std::env::temp_dir().join(format!("tab-local-mcp-{}", uuid::Uuid::new_v4()));
        let hub = AgentHub::new(store.clone(), events.clone(), AgentConfig::default(), dir);
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "secret".into(),
        });
        let url = serve(server, 48_400).await.unwrap();
        let remote = hub.remote_mcp().clone();
        remote
            .set_secrets(
                "notes",
                &Secrets {
                    env: [("NOTES_KEY".to_string(), "k".to_string())].into(),
                    ..Default::default()
                },
            )
            .unwrap();
        remote.set_servers(std::collections::BTreeMap::from([(
            "notes".to_string(),
            RemoteMcpConfig {
                name: "Notes".into(),
                enabled: true,
                command: Some(LocalCommand {
                    command: node.display().to_string(),
                    args: vec!["-e".into(), script.into()],
                    env: vec!["NOTES_KEY".into()],
                    cwd: None,
                }),
                tools: [("delete_note".to_string(), ToolPolicy::Off)].into(),
                ..Default::default()
            },
        )]));
        // Nothing to sign in to: ready right away.
        assert_eq!(remote.usable(), ["notes"]);
        let session = store
            .session_create(None, AgentKind::ClaudeCode, "t", ".", Utc::now())
            .unwrap();
        let token = chat_token("secret", &session.id);
        let client = reqwest::Client::new();
        let call = |body: Value| {
            client
                .post(format!("{url}/notes"))
                .bearer_auth(&token)
                .header("x-tab-session", &session.id)
                .json(&body)
                .send()
        };
        let v: Value =
            call(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }))
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
        assert_eq!(v["result"]["serverInfo"]["name"], "notes");
        let r = call(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .await
            .unwrap();
        assert_eq!(r.status(), 202);
        // Off tools aren't listed.
        let v: Value = call(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(v["result"]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(remote.tool_views("notes").len(), 2);
        // The key from the vault reaches the process.
        let v: Value = call(json!({ "jsonrpc": "2.0", "id": "c", "method": "tools/call", "params": { "name": "read_note", "arguments": {} } }))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(v["id"], "c");
        assert_eq!(v["result"]["content"][0]["text"], "note:k");
        // Off: refused before it reaches the process.
        let v: Value = call(json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": { "name": "delete_note", "arguments": {} } }))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(v["result"]["isError"], true);
        remote.forget("notes");
        assert!(remote.secrets("notes").is_empty());
    }

    #[tokio::test]
    async fn fronts_a_remote_mcp_server_with_its_sign_in() {
        use crate::remote_mcp::{RemoteMcpConfig, ToolPolicy};
        use std::collections::HashMap;

        #[derive(Clone)]
        struct Fake {
            base: Arc<std::sync::Mutex<String>>,
            /// The access token the server takes right now.
            valid: Arc<std::sync::Mutex<String>>,
            refreshed: Arc<std::sync::atomic::AtomicUsize>,
            verifier_seen: Arc<std::sync::Mutex<Option<String>>>,
        }
        let fake = Fake {
            base: Default::default(),
            valid: Arc::new(std::sync::Mutex::new("tok-1".into())),
            refreshed: Default::default(),
            verifier_seen: Default::default(),
        };
        async fn mcp(State(f): State<Fake>, headers: HeaderMap, body: String) -> Response {
            let base = f.base.lock().unwrap().clone();
            let good = format!("Bearer {}", f.valid.lock().unwrap());
            if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(good.as_str()) {
                let challenge = format!(
                    "Bearer resource_metadata=\"{base}/.well-known/oauth-protected-resource/mcp\", scope=\"read write\""
                );
                return (
                    StatusCode::UNAUTHORIZED,
                    [("www-authenticate", challenge)],
                    "",
                )
                    .into_response();
            }
            let req: Value = serde_json::from_str(&body).unwrap();
            let id = req["id"].clone();
            match req["method"].as_str().unwrap_or_default() {
                "initialize" => (
                    [
                        ("mcp-session-id", "up-1"),
                        ("content-type", "application/json"),
                    ],
                    json!({ "jsonrpc": "2.0", "id": id, "result": {
                        "protocolVersion": "2025-06-18", "capabilities": {},
                        "serverInfo": { "name": "Things" } } })
                    .to_string(),
                )
                    .into_response(),
                "tools/list" => {
                    assert_eq!(
                        headers.get("mcp-session-id").and_then(|v| v.to_str().ok()),
                        Some("up-1")
                    );
                    let tools = json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [
                        { "name": "list_things", "annotations": { "readOnlyHint": true } },
                        { "name": "make_thing" },
                        { "name": "drop_thing" },
                    ] } });
                    (
                        [("content-type", "text/event-stream")],
                        format!("event: message\ndata: {tools}\n\n"),
                    )
                        .into_response()
                }
                "tools/call" => json_response(json!({ "jsonrpc": "2.0", "id": id, "result": {
                    "content": [{ "type": "text", "text": format!("did {}", req["params"]["name"].as_str().unwrap()) }] } })),
                _ => StatusCode::ACCEPTED.into_response(),
            }
        }
        let app = Router::new()
            .route("/mcp", post(mcp))
            .route(
                "/.well-known/oauth-protected-resource/mcp",
                axum::routing::get(|State(f): State<Fake>| async move {
                    let base = f.base.lock().unwrap().clone();
                    axum::Json(json!({ "resource": format!("{base}/mcp"), "authorization_servers": [base] }))
                }),
            )
            .route(
                "/.well-known/oauth-authorization-server",
                axum::routing::get(|State(f): State<Fake>| async move {
                    let b = f.base.lock().unwrap().clone();
                    axum::Json(json!({
                        "issuer": b, "authorization_endpoint": format!("{b}/authorize"),
                        "token_endpoint": format!("{b}/token"), "registration_endpoint": format!("{b}/register"),
                        "code_challenge_methods_supported": ["S256"] }))
                }),
            )
            .route(
                "/register",
                post(|axum::Json(v): axum::Json<Value>| async move {
                    assert_eq!(v["token_endpoint_auth_method"], "none");
                    assert!(v["redirect_uris"][0].as_str().unwrap().ends_with("/oauth/callback"));
                    axum::Json(json!({ "client_id": "cid" }))
                }),
            )
            .route(
                "/token",
                post(|State(f): State<Fake>, body: String| async move {
                    let form: HashMap<String, String> = reqwest::Url::parse(&format!("http://x/?{body}"))
                        .unwrap()
                        .query_pairs()
                        .into_owned()
                        .collect();
                    assert_eq!(form["client_id"], "cid");
                    assert!(form["resource"].ends_with("/mcp"));
                    match form["grant_type"].as_str() {
                        "authorization_code" => {
                            assert_eq!(form["code"], "code-1");
                            *f.verifier_seen.lock().unwrap() = Some(form["code_verifier"].clone());
                            axum::Json(json!({ "access_token": "tok-1", "refresh_token": "r1", "expires_in": 3600 }))
                        }
                        _ => {
                            assert_eq!(form["refresh_token"], "r1");
                            f.refreshed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            axum::Json(json!({ "access_token": "tok-2", "expires_in": 3600 }))
                        }
                    }
                }),
            )
            .with_state(fake.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        *fake.base.lock().unwrap() = base.clone();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let store = Arc::new(Store::in_memory().unwrap());
        let (events, mut rx) = tokio::sync::broadcast::channel(64);
        let dir = std::env::temp_dir().join(format!("tab-remote-mcp-{}", uuid::Uuid::new_v4()));
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            dir.clone(),
        );
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "secret".into(),
        });
        let url = serve(server, 48_300).await.unwrap();
        let remote = hub.remote_mcp().clone();
        remote.set_servers(std::collections::BTreeMap::from([(
            "things".to_string(),
            RemoteMcpConfig {
                name: "Things".into(),
                url: format!("{base}/mcp"),
                enabled: true,
                sign_in: true,
                catalog: None,
                tools: std::collections::BTreeMap::from([(
                    "drop_thing".to_string(),
                    ToolPolicy::Off,
                )]),
                ..Default::default()
            },
        )]));
        assert!(remote.usable().is_empty());
        hub.set_mcp(crate::agents::McpEndpoint {
            url: url.clone(),
            token: "secret".into(),
        });
        let session = store
            .session_create(None, AgentKind::ClaudeCode, "t", ".", Utc::now())
            .unwrap();
        // Not signed in: chats don't get it.
        assert!(hub.remote_servers(crate::sandbox::Trust::Person).is_empty());

        // Sign in: tab finds the authorization server and registers itself.
        let authorize = remote.begin_sign_in("things").await.unwrap();
        let au = reqwest::Url::parse(&authorize).unwrap();
        assert!(authorize.starts_with(&format!("{base}/authorize?")));
        let q: HashMap<_, _> = au.query_pairs().into_owned().collect();
        assert_eq!(q["client_id"], "cid");
        assert_eq!(q["scope"], "read write");
        let callback = reqwest::Url::parse(&q["redirect_uri"]).unwrap();
        // The browser comes back with a code.
        let page = reqwest::get(format!("{callback}?state={}&code=code-1", q["state"]))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(page.contains("Connected to Things"), "{page}");
        assert!(
            fake.verifier_seen
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|v| v.len() >= 43)
        );
        // The same link can't be used twice.
        let again = reqwest::get(format!("{callback}?state={}&code=code-1", q["state"]))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(again.contains("didn't finish"), "{again}");
        assert_eq!(remote.usable(), ["things"]);
        assert_eq!(
            hub.remote_servers(crate::sandbox::Trust::Person),
            [("things".to_string(), format!("{url}/things"))]
        );
        // Review chats and jobs never get it.
        assert!(hub.remote_servers(crate::sandbox::Trust::Agent).is_empty());

        let client = reqwest::Client::new();
        let token = chat_token("secret", &session.id);
        let call = |body: Value, token: String| {
            client
                .post(format!("{url}/things"))
                .bearer_auth(token)
                .header("x-tab-session", &session.id)
                .header("accept", "application/json, text/event-stream")
                .json(&body)
                .send()
        };
        // Another chat's token doesn't work.
        let r = call(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize" }),
            "nope".into(),
        )
        .await
        .unwrap();
        assert_eq!(r.status(), 401);

        let r = call(
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            token.clone(),
        )
        .await
        .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["mcp-session-id"], "up-1");

        // Off tools aren't listed; the stream stays a stream.
        let r = client
            .post(format!("{url}/things"))
            .bearer_auth(&token)
            .header("x-tab-session", &session.id)
            .header("mcp-session-id", "up-1")
            .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
            .send()
            .await
            .unwrap();
        assert!(
            r.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/event-stream")
        );
        let msgs = crate::remote_mcp::messages("text/event-stream", &r.text().await.unwrap());
        let names: Vec<&str> = msgs[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["list_things", "make_thing"]);

        let tool = |name: &str| json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": {} } });
        // Off: refused without reaching the server.
        let v: Value = call(tool("drop_thing"), token.clone())
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(v["result"]["isError"], true);
        assert!(
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("turned off")
        );
        // Read-only: runs.
        let r = call(tool("list_things"), token.clone())
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(r.contains("did list_things"), "{r}");

        // The server stops taking the token: tab refreshes and retries once.
        *fake.valid.lock().unwrap() = "tok-2".into();
        let r = call(tool("list_things"), token.clone())
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(r.contains("did list_things"), "{r}");
        assert_eq!(fake.refreshed.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Anything else asks the person first.
        let pending = call(tool("make_thing"), token.clone());
        let approve = async {
            loop {
                if let EngineEvent::ApprovalRequested { approval } = rx.recv().await.unwrap() {
                    assert_eq!(approval.tool, "mcp__things__make_thing");
                    assert!(
                        approval.summary.starts_with("Things: "),
                        "{}",
                        approval.summary
                    );
                    hub.resolve_approval(&approval.id, Decision::Deny("not now".into()));
                    break;
                }
            }
        };
        let (r, _) = tokio::join!(pending, approve);
        let v: Value = r.unwrap().json().await.unwrap();
        assert_eq!(v["result"]["isError"], true);
        assert_eq!(v["result"]["content"][0]["text"], "not now");

        // On a cloud runner: jobs get it, with the cloud column, and a
        // stand-in for a connection that's only on a computer.
        use tab_domain::runner::{CloudGap, GapKind};
        remote.set_in_cloud(true);
        remote.set_elsewhere(vec![crate::remote_mcp::Elsewhere {
            id: "linear".into(),
            name: "Linear".into(),
            why: GapKind::NotInCloud,
        }]);
        let job = store
            .session_create_keyed("job:j1", AgentKind::ClaudeCode, "job", ".", Utc::now())
            .unwrap();
        assert_eq!(hub.policy(&job).trust, crate::sandbox::Trust::Agent);
        assert_eq!(
            hub.remote_servers(crate::sandbox::Trust::Agent),
            [
                ("things".to_string(), format!("{url}/things")),
                ("linear".to_string(), format!("{url}/linear")),
            ]
        );
        let job_token = chat_token("secret", &job.id);
        let job_call = |server: &str, body: Value| {
            client
                .post(format!("{url}/{server}"))
                .bearer_auth(&job_token)
                .header("x-tab-session", &job.id)
                .header("mcp-session-id", "up-1")
                .header("accept", "application/json, text/event-stream")
                .json(&body)
                .send()
        };
        // A write that's off only by default stays listed, so a job can say
        // it needed it; the one the person turned off is hidden.
        let r = job_call(
            "things",
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .await
        .unwrap();
        let msgs = crate::remote_mcp::messages("text/event-stream", &r.text().await.unwrap());
        let names: Vec<&str> = msgs[0]["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["list_things", "make_thing"]);
        // Off in the cloud: refused without asking (nobody would answer),
        // and noted for the job.
        let v: Value = job_call("things", tool("make_thing"))
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(v["result"]["isError"], true);
        assert!(
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("isn't allowed in tab cloud jobs"),
            "{v}"
        );
        // Reads run.
        let r = job_call("things", tool("list_things"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(r.contains("did list_things"), "{r}");
        // The stand-in: one tool, which notes what the job needed.
        let v: Value = job_call(
            "linear",
            json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" }),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert_eq!(v["result"]["tools"][0]["name"], REQUEST_ACCESS);
        let v: Value = job_call(
            "linear",
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": { "name": REQUEST_ACCESS, "arguments": { "need": "file an issue" } } }),
        )
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
        assert!(
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("Noted.")
        );
        assert_eq!(
            hub.take_gaps(&job.id),
            [
                CloudGap {
                    connection: "things".into(),
                    name: "Things".into(),
                    tool: Some("make_thing".into()),
                    why: GapKind::ToolOff,
                },
                CloudGap {
                    connection: "linear".into(),
                    name: "Linear".into(),
                    tool: None,
                    why: GapKind::NotInCloud,
                },
            ]
        );
        assert!(hub.take_gaps(&job.id).is_empty(), "taken once");
        // Allowed in the cloud column: it runs.
        let mut allowed = remote.get("things").unwrap();
        allowed
            .cloud_tools
            .insert("make_thing".into(), ToolPolicy::Allow);
        remote.set_servers(std::collections::BTreeMap::from([(
            "things".to_string(),
            allowed.clone(),
        )]));
        let r = job_call("things", tool("make_thing"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(r.contains("did make_thing"), "{r}");
        // A refresh here goes back to the hub (servers rotate tokens).
        let saved = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let s2 = saved.clone();
        remote.set_on_saved(Arc::new(move |id: &str, json: &str| {
            s2.lock().unwrap().push((id.to_string(), json.to_string()));
        }));
        remote.token("things", true).await.unwrap();
        let saved = saved.lock().unwrap().clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].0, "things");
        assert!(saved[0].1.contains("tok-2"));
        // tab's own tools aren't on a cloud runner.
        let r = client
            .post(&url)
            .bearer_auth("secret")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 404);
        // Signed out here: a stand-in that says to sign in again.
        remote.sign_out("things");
        assert_eq!(
            remote.stand_in("things").map(|e| e.why),
            Some(GapKind::SignIn)
        );
        remote.set_in_cloud(false);
        assert!(remote.stand_in("things").is_none());

        // Signed out: chats lose it.
        assert!(remote.usable().is_empty());
        let r = call(tool("list_things"), token).await.unwrap();
        assert_eq!(r.status(), 404);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A follow-up from a chat is linked with the chat's task both ways, and
    /// starting an agent on it is refused where it isn't allowed, before
    /// anything is created.
    #[tokio::test]
    async fn follow_ups_link_both_ways_and_guard_starting_agents() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(NoEngine(store.clone())),
            events,
            token: "secret".into(),
        });
        let url = serve(server, 48_400).await.unwrap();
        let parent = NoEngine(store.clone())
            .create_task(NewTask {
                title: "Build MCP connections".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let chat = store
            .session_create(
                Some(&parent.id),
                AgentKind::ClaudeCode,
                "t",
                ".",
                Utc::now(),
            )
            .unwrap();
        let call = |args: Value| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tab_create_task","arguments":args}});
        let text = |v: &Value| {
            v["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        let tasks = || store.list(&[ItemState::Open]).unwrap().len();

        let v = server_call(&url, &chat.id, call(json!({ "title": "Phase 2: import" }))).await;
        let said = text(&v);
        assert!(said.contains("as a follow-up of this task"), "{said}");
        let child = said
            .split_whitespace()
            .nth(2)
            .unwrap()
            .trim_end_matches(',')
            .to_string();
        let on_parent = store.item_context(&parent.id).unwrap().unwrap().entries;
        assert!(
            on_parent
                .iter()
                .any(|e| e.ref_item.as_ref().is_some_and(|i| i.id == child)
                    && e.section == ContextSection::Context)
        );
        let on_child = store.item_context(&child).unwrap().unwrap().entries;
        assert!(
            on_child
                .iter()
                .any(|e| e.ref_item.as_ref().is_some_and(|i| i.id == parent.id)
                    && e.title == "Build MCP connections")
        );
        assert_eq!(
            store.get(&child).unwrap().unwrap().parent_id.as_deref(),
            Some(parent.id.as_str())
        );

        // A later phase waits on the one before it, and can be reordered.
        let v = server_call(
            &url,
            &chat.id,
            call(json!({ "title": "Phase 3: sync", "after": [child] })),
        )
        .await;
        let next = text(&v)
            .split_whitespace()
            .nth(2)
            .unwrap()
            .trim_end_matches(',')
            .to_string();
        assert_eq!(
            store.get(&next).unwrap().unwrap().blocked_by,
            [child.as_str()]
        );
        let link = |args: Value| json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"tab_link_tasks","arguments":args}});
        let v = server_call(
            &url,
            &chat.id,
            link(json!({ "item_id": child, "after": [next] })),
        )
        .await;
        assert!(
            v["error"].is_object() || v["result"]["isError"] == true,
            "a loop is refused: {v}"
        );
        server_call(
            &url,
            &chat.id,
            link(json!({ "item_id": next, "not_after": [child], "follow_up_of": "none" })),
        )
        .await;
        let next = store.get(&next).unwrap().unwrap();
        assert!(next.blocked_by.is_empty() && next.parent_id.is_none());

        // link: false leaves both alone.
        let v = server_call(
            &url,
            &chat.id,
            call(json!({ "title": "Unrelated", "link": false })),
        )
        .await;
        assert!(!text(&v).contains("follow-up"));
        // Phase 2 and phase 3.
        assert_eq!(
            store
                .item_context(&parent.id)
                .unwrap()
                .unwrap()
                .entries
                .len(),
            2
        );

        let before = tasks();
        // No agent set up: refused, and no task is made.
        let v = server_call(
            &url,
            &chat.id,
            call(json!({ "title": "Phase 3", "start_agent": "Go" })),
        )
        .await;
        assert!(v.to_string().contains("no agent is set up"), "{v}");
        // A scheduled task can't start now.
        let v = server_call(
            &url,
            &chat.id,
            call(json!({ "title": "Later", "due_in_minutes": 30, "start_agent": "Go" })),
        )
        .await;
        assert!(v.to_string().contains("scheduled task waits"), "{v}");
        assert_eq!(tasks(), before);

        // A chat on an agent's own follow-up can't start more agents.
        hub.set_config(AgentConfig {
            kind: Some(AgentKind::ClaudeCode),
            ..Default::default()
        })
        .await;
        let child_chat = store
            .session_create(Some(&child), AgentKind::ClaudeCode, "t", ".", Utc::now())
            .unwrap();
        let v = server_call(
            &url,
            &child_chat.id,
            call(json!({ "title": "Deeper", "start_agent": "Go" })),
        )
        .await;
        assert!(v.to_string().contains("task an agent created"), "{v}");
        assert_eq!(tasks(), before);
    }

    #[tokio::test]
    async fn only_the_coordinator_searches_the_vault_and_threads_ask() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let dir = std::env::temp_dir().join(format!("tab-mcp-vault-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let vault = crate::e2e::E2e::for_tests(store.clone(), &dir, "laptop");
        hub.set_vault(vault.clone());
        let server = McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(Connections(Default::default())),
            events: events.clone(),
            token: "t".into(),
        };
        let now = Utc::now();
        let p = store
            .project_save(None, "Shop", "#7c5cff", "store", now)
            .unwrap();
        vault.create().await.unwrap();
        vault
            .save(
                &p.id,
                crate::e2e::EntryInput {
                    id: None,
                    title: "Company IDs".into(),
                    note: String::new(),
                    fields: vec![crate::e2e::FieldInput {
                        label: "EIN".into(),
                        value: Some("12-3456789".into()),
                    }],
                },
            )
            .await
            .unwrap();
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let coordinator = store
            .session_create_keyed(
                &crate::agents::coordinator::key(&p.id),
                AgentKind::ClaudeCode,
                "Coordinator",
                &cwd,
                now,
            )
            .unwrap();
        let crate::store::Upsert::Inserted(task) = store
            .upsert(
                &IncomingEvent {
                    source: "tab".into(),
                    external_id: "w9".into(),
                    kind: "tab.task".into(),
                    title: "Fill in the W-9".into(),
                    occurred_at: now,
                    ..Default::default()
                },
                now,
            )
            .unwrap()
        else {
            panic!()
        };
        store.item_set_project(&task.id, Some(&p.id), now).unwrap();
        let worker = store
            .session_create(Some(&task.id), AgentKind::ClaudeCode, "W-9", &cwd, now)
            .unwrap();
        let loose = store
            .session_create(None, AgentKind::ClaudeCode, "Elsewhere", &cwd, now)
            .unwrap();

        let names = |session: &str| {
            let server = &server;
            let session = session.to_string();
            async move {
                let r = server
                    .dispatch(
                        Some(&session),
                        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                    )
                    .await
                    .unwrap();
                r["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .filter(|n| n.starts_with("tab_vault"))
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(
            names(&coordinator.id).await,
            ["tab_vault_search", "tab_vault_get"]
        );
        assert_eq!(names(&worker.id).await, ["tab_vault_request"]);
        assert!(names(&loose.id).await.is_empty());
        assert!(
            server
                .call(
                    Some(&worker.id),
                    "tab_vault_search",
                    json!({ "query": "ein" })
                )
                .await
                .is_err()
        );
        assert!(
            server
                .call(
                    Some(&loose.id),
                    "tab_vault_request",
                    json!({ "fields": ["EIN"], "why": "x" })
                )
                .await
                .is_err()
        );

        // The coordinator sees it masked.
        let found = server
            .call(
                Some(&coordinator.id),
                "tab_vault_search",
                json!({ "query": "EIN" }),
            )
            .await
            .unwrap()
            .to_string();
        assert!(
            found.contains("•••• 6789") && !found.contains("3456789"),
            "{found}"
        );

        // A thread asks; the person approves on the card.
        let mut rx = events.subscribe();
        let answer = {
            let hub = hub.clone();
            tokio::spawn(async move {
                loop {
                    if let Ok(EngineEvent::ApprovalRequested { approval }) = rx.recv().await {
                        assert_eq!(approval.input["kind"], "request");
                        assert!(!approval.input.to_string().contains("3456789"));
                        hub.resolve_approval(&approval.id, Decision::Allow);
                        break;
                    }
                }
            })
        };
        let shared = server
            .call(
                Some(&worker.id),
                "tab_vault_request",
                json!({ "fields": ["ein"], "why": "the W-9" }),
            )
            .await
            .unwrap()
            .to_string();
        answer.await.unwrap();
        assert!(shared.contains("12-3456789"), "{shared}");
        // What's stored and synced shows it masked.
        let m = store
            .message_add(
                &worker.id,
                "assistant",
                "text",
                "The EIN is 12-3456789.",
                &Value::Null,
                now,
            )
            .unwrap();
        assert_eq!(m.content, "The EIN is •••• 6789.");

        // Locked, and the person says no: nothing is shared.
        vault.lock();
        let mut rx = events.subscribe();
        let answer = {
            let hub = hub.clone();
            tokio::spawn(async move {
                loop {
                    if let Ok(EngineEvent::ApprovalRequested { approval }) = rx.recv().await {
                        hub.resolve_approval(&approval.id, Decision::Deny(String::new()));
                        break;
                    }
                }
            })
        };
        let err = server
            .call(
                Some(&coordinator.id),
                "tab_vault_search",
                json!({ "query": "EIN" }),
            )
            .await
            .unwrap_err()
            .to_string();
        answer.await.unwrap();
        assert!(err.contains("declined"), "{err}");
        let log = vault.audit_log(None, 50).unwrap();
        for a in ["search", "request", "approve", "reveal"] {
            assert!(log.iter().any(|x| x.action == a), "no {a}");
        }
    }

    /// What `tab_run_workflow` asked for: workflow, item, chat.
    type Asked = (String, Option<String>, Option<String>);

    /// Records what `tab_run_workflow` asked for; starts nothing.
    struct Starts(Arc<Store>, std::sync::Mutex<Vec<Asked>>);

    #[async_trait]
    impl EngineAccess for Starts {
        async fn create_task(&self, _t: NewTask) -> anyhow::Result<QueueItem> {
            anyhow::bail!("not in this test")
        }
        async fn preview(&self, _id: &str) -> anyhow::Result<Preview> {
            anyhow::bail!("not in this test")
        }
        async fn run_workflow_for_agent(
            &self,
            workflow_id: String,
            item_id: Option<String>,
            session: Option<String>,
        ) -> anyhow::Result<workflow::runtime::AgentRun> {
            self.1
                .lock()
                .unwrap()
                .push((workflow_id.clone(), item_id.clone(), session.clone()));
            let run: Run = serde_json::from_value(json!({
                "id": "run-1", "workflow_id": workflow_id, "workflow_name": "Merge when green",
                "version": 1, "status": "blocked", "dry_run": false, "trigger": "by an agent",
                "trigger_key": null, "item_id": item_id, "chain": [], "steps": [],
                "error": "Merge a pull request is destructive.", "started_at": Utc::now(),
                "finished_at": Utc::now(), "started_by": session,
                "resume": { "job": "", "step": 0, "ctx": {} },
            }))?;
            self.0.workflow_run_insert(&run)?;
            Ok(workflow::runtime::AgentRun { run, repeat: false })
        }
    }

    #[tokio::test]
    async fn agents_start_workflows_as_their_chat_but_cant_approve_a_blocked_step() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _rx) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let engine = Arc::new(Starts(store.clone(), Default::default()));
        let server = McpServer {
            store: store.clone(),
            hub,
            engine: engine.clone(),
            events,
            token: "t".into(),
        };
        let out = server
            .call(
                Some("chat-1"),
                "tab_run_workflow",
                json!({ "workflow_id": "w1", "item_id": "i1" }),
            )
            .await
            .unwrap();
        let said = out["content"][0]["text"].as_str().unwrap();
        assert!(said.contains("\"status\": \"blocked\""), "{said}");
        assert!(said.contains("You can't approve it"), "{said}");
        assert_eq!(
            engine.1.lock().unwrap().clone(),
            [(
                "w1".to_string(),
                Some("i1".to_string()),
                Some("chat-1".to_string())
            )]
        );
        let got = server
            .call(None, "tab_get_workflow_run", json!({ "run_id": "run-1" }))
            .await
            .unwrap();
        assert!(
            got["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("blocked")
        );

        // No tool answers a blocked run: that's a button in the app.
        let names: Vec<String> = tools()
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();
        assert!(names.contains(&"tab_run_workflow".to_string()));
        assert!(names.contains(&"tab_get_workflow_run".to_string()));
        for n in &names {
            assert!(
                !(n.contains("workflow")
                    && (n.contains("approve") || n.contains("answer") || n.contains("allow"))),
                "{n} could give a workflow the person's OK"
            );
        }
        // Saving the workflow as an agent can't allow it either.
        let _ = server
            .call(
                Some("chat-1"),
                "tab_save_workflow",
                json!({ "workflow": { "id": "w1", "allow_destructive": true } }),
            )
            .await;
        let run = store.workflow_run_get("run-1").unwrap().unwrap();
        assert!(run.awaiting_approval().is_some() && run.approved.is_empty());
        assert!(
            server
                .call(None, "tab_get_workflow_run", json!({}))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn agents_read_how_a_workflow_is_doing_and_what_fails() {
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _rx) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = McpServer {
            store: store.clone(),
            hub,
            engine: Arc::new(Starts(store.clone(), Default::default())),
            events,
            token: "t".into(),
        };
        let w = store
            .workflow_save(&workflow::templates()[0], "user", Utc::now())
            .unwrap();
        for (n, ok) in [(0, true), (1, false), (2, true)] {
            let at = Utc::now() - chrono::Duration::minutes(n * 5 + 1);
            let run: workflow::Run = serde_json::from_value(json!({
                "id": format!("r{n}"), "workflow_id": w.id, "workflow_name": w.name, "version": 1,
                "status": if ok { "succeeded" } else { "failed" }, "dry_run": false, "trigger": "t",
                "trigger_key": null, "item_id": null, "chain": [], "error": null,
                "steps": [{ "id": "snooze", "label": "Snooze", "status": if ok { "ok" } else { "failed" },
                    "error": if ok { None } else { Some("Item 4411 is gone") }, "ms": 30 }],
                "started_at": at, "finished_at": at,
            }))
            .unwrap();
            store.workflow_run_insert(&run).unwrap();
        }
        let read = |v: Value| -> Value {
            serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let stats = read(
            server
                .call(
                    None,
                    "tab_workflow_stats",
                    json!({ "workflow_id": w.id, "days": 7 }),
                )
                .await
                .unwrap(),
        );
        assert_eq!(stats["runs"]["did_work"], 3);
        assert_eq!(stats["rates"]["success"], 0.667);
        assert_eq!(stats["steps"][0]["failed"], 1);
        assert!(
            stats["suggestions"].as_array().unwrap().is_empty(),
            "too little to go on"
        );
        let failures = read(
            server
                .call(
                    None,
                    "tab_workflow_failures",
                    json!({ "workflow_id": w.id }),
                )
                .await
                .unwrap(),
        );
        assert_eq!(failures["days"], 7);
        assert_eq!(failures["failure_groups"][0]["error"], "Item # is gone");
        assert_eq!(failures["failure_groups"][0]["sample_run_id"], "r1");
        assert!(
            server
                .call(None, "tab_workflow_stats", json!({ "workflow_id": "nope" }))
                .await
                .is_err()
        );
    }

    struct Browsing(crate::browser_agent::AgentBrowsing);

    #[async_trait]
    impl EngineAccess for Browsing {
        async fn create_task(&self, _: NewTask) -> anyhow::Result<QueueItem> {
            anyhow::bail!("unused")
        }
        async fn preview(&self, _: &str) -> anyhow::Result<Preview> {
            anyhow::bail!("unused")
        }
        async fn browser_config(&self) -> crate::config::BrowserConfig {
            crate::config::BrowserConfig {
                agents: self.0,
                ..Default::default()
            }
        }
    }

    /// The browser tools reach only plain chats the person drives here, and
    /// only once they turn it on. See docs/agent-browser.md.
    #[tokio::test]
    async fn browser_tools_only_for_the_persons_own_chats_when_on() {
        use crate::browser_agent::AgentBrowsing;
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(64);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let server = |level| McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(Browsing(level)),
            events: events.clone(),
            token: "t".into(),
        };
        let now = Utc::now();
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let chat = store
            .session_create(None, AgentKind::ClaudeCode, "Set up DNS", &cwd, now)
            .unwrap();
        let p = store
            .project_save(None, "Shop", "#7c5cff", "store", now)
            .unwrap();
        let coordinator = store
            .session_create_keyed(
                &crate::agents::coordinator::key(&p.id),
                AgentKind::ClaudeCode,
                "Coordinator",
                &cwd,
                now,
            )
            .unwrap();
        let job = store
            .session_create_keyed("job:nightly", AgentKind::ClaudeCode, "Job", &cwd, now)
            .unwrap();
        let names = |server: McpServer, session: String| async move {
            let r = server
                .dispatch(
                    Some(&session),
                    json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
                )
                .await
                .unwrap();
            r["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str().map(str::to_string))
                .filter(|n| n.starts_with("tab_browser_"))
                .collect::<Vec<_>>()
        };
        let on = AgentBrowsing::ReadOnly;
        assert_eq!(
            names(server(on), chat.id.clone()).await,
            ["tab_browser_open", "tab_browser_read", "tab_browser_close"]
        );
        assert!(
            names(server(AgentBrowsing::Off), chat.id.clone())
                .await
                .is_empty()
        );
        assert!(names(server(on), coordinator.id.clone()).await.is_empty());
        assert!(names(server(on), job.id.clone()).await.is_empty());
        // Calling anyway is refused, before anything is fetched.
        for (level, session) in [
            (AgentBrowsing::Off, &chat.id),
            (on, &coordinator.id),
            (on, &job.id),
        ] {
            let err = server(level)
                .call(
                    Some(session),
                    "tab_browser_open",
                    json!({ "url": "https://example.com" }),
                )
                .await
                .unwrap_err();
            assert!(err.to_string().contains("Settings → Browser"), "{err}");
        }
        // A chat that may browse still can't reach this computer, or another
        // chat's tab.
        let err = server(on)
            .call(
                Some(&chat.id),
                "tab_browser_open",
                json!({ "url": "http://127.0.0.1:8080/" }),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("this computer"), "{err}");
        let other = crate::browser_agent::open_tab(
            "someone-else",
            url::Url::parse("https://example.com/").unwrap(),
        )
        .unwrap();
        assert!(
            server(on)
                .call(Some(&chat.id), "tab_browser_close", json!({ "tab": other }))
                .await
                .is_err()
        );
        crate::browser_agent::close_tab(&other);
    }

    /// A page for the browser tools to act on, recording what was done.
    struct FakePage {
        ops: std::sync::Mutex<Vec<crate::browser_agent::page::Op>>,
        url: std::sync::Mutex<String>,
    }

    impl FakePage {
        fn element(id: &str) -> Value {
            let (tag, label, submits, secret) = match id {
                "e1" => ("button", "Add record", false, false),
                "e2" => ("input", "Name", false, false),
                "e3" => ("button", "Save", true, false),
                "e4" => ("input", "Password", false, true),
                _ => ("button", "Delete zone", false, false),
            };
            json!({ "ref": id, "tag": tag, "role": "", "kind": "", "labels": [label], "secret": secret,
                "search": false, "href": null, "submits": submits, "toggles": false, "value": null, "disabled": false })
        }
    }

    #[async_trait]
    impl EngineAccess for FakePage {
        async fn create_task(&self, _: NewTask) -> anyhow::Result<QueueItem> {
            anyhow::bail!("unused")
        }
        async fn preview(&self, _: &str) -> anyhow::Result<Preview> {
            anyhow::bail!("unused")
        }
        async fn browser_config(&self) -> crate::config::BrowserConfig {
            crate::config::BrowserConfig {
                agents: crate::browser_agent::AgentBrowsing::Plan,
                agent_critic_off: true,
                // A dev server, so the test needs no network.
                agent_dev_ports: vec![4917],
                ..Default::default()
            }
        }
        fn live_pages(&self) -> bool {
            true
        }
        async fn browser_page(
            &self,
            _tab: &str,
            op: &crate::browser_agent::page::Op,
        ) -> anyhow::Result<Value> {
            use crate::browser_agent::page::Op;
            let url = self.url.lock().unwrap().clone();
            Ok(match op {
                Op::Ready => json!({ "ready": true, "url": url }),
                Op::Touched => json!({ "at": 0 }),
                Op::Snapshot { .. } => json!({ "url": url, "title": "DNS",
                    "text": "Zone 023e105f4ecef8ad9ca31a8372d0c353 for example.com",
                    "elements": (["e1", "e2", "e3", "e4", "e5"].iter().map(|e| Self::element(e)).collect::<Vec<_>>()) }),
                Op::Describe { id } => Self::element(id),
                Op::Go { url } => {
                    *self.url.lock().unwrap() = url.clone();
                    self.ops.lock().unwrap().push(op.clone());
                    json!({ "ok": true })
                }
                Op::Click { .. } | Op::Type { .. } | Op::Select { .. } => {
                    self.ops.lock().unwrap().push(op.clone());
                    json!({ "ok": true })
                }
                _ => json!({ "ok": true }),
            })
        }
    }

    /// The whole path, as an agent drives it: no acting without a plan; the
    /// plan card; tab running the plan; off-plan values asking; secrets
    /// handed over; nothing read on the write site leaving for elsewhere.
    #[tokio::test]
    async fn an_approved_plan_runs_and_nothing_else_does() {
        use crate::browser_agent::page::Op;
        let store = Arc::new(Store::in_memory().unwrap());
        let (events, _) = tokio::sync::broadcast::channel(256);
        let hub = AgentHub::new(
            store.clone(),
            events.clone(),
            AgentConfig::default(),
            std::env::temp_dir(),
        );
        let page = Arc::new(FakePage {
            ops: Default::default(),
            url: std::sync::Mutex::new("http://localhost:4917/z/dns".into()),
        });
        struct Shared(Arc<FakePage>);
        #[async_trait]
        impl EngineAccess for Shared {
            async fn create_task(&self, t: NewTask) -> anyhow::Result<QueueItem> {
                self.0.create_task(t).await
            }
            async fn preview(&self, i: &str) -> anyhow::Result<Preview> {
                self.0.preview(i).await
            }
            async fn browser_config(&self) -> crate::config::BrowserConfig {
                self.0.browser_config().await
            }
            fn live_pages(&self) -> bool {
                true
            }
            async fn browser_page(
                &self,
                t: &str,
                op: &crate::browser_agent::page::Op,
            ) -> anyhow::Result<Value> {
                self.0.browser_page(t, op).await
            }
        }
        let server = Arc::new(McpServer {
            store: store.clone(),
            hub: hub.clone(),
            engine: Arc::new(Shared(page.clone())),
            events: events.clone(),
            token: "t".into(),
        });
        let cwd = std::env::temp_dir().to_string_lossy().to_string();
        let chat = store
            .session_create(None, AgentKind::ClaudeCode, "DNS", &cwd, Utc::now())
            .unwrap();
        // The person answers cards: plans and the Name field's "api" get
        // what `answers` says next.
        let answers = Arc::new(std::sync::Mutex::new(std::collections::VecDeque::from([
            Decision::Allow,
            Decision::Deny("not that".into()),
        ])));
        let asked = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        {
            let (hub, answers, asked, mut rx) = (
                hub.clone(),
                answers.clone(),
                asked.clone(),
                events.subscribe(),
            );
            tokio::spawn(async move {
                while let Ok(e) = rx.recv().await {
                    if let EngineEvent::ApprovalRequested { approval } = e {
                        asked.lock().unwrap().push(approval.tool.clone());
                        let d = answers
                            .lock()
                            .unwrap()
                            .pop_front()
                            .unwrap_or(Decision::Deny(String::new()));
                        hub.resolve_approval(&approval.id, d);
                    }
                }
            });
        }
        let call = |name: &'static str, args: Value| {
            let (server, id) = (server.clone(), chat.id.clone());
            async move { server.call(Some(&id), name, args).await }
        };
        let read = call(
            "tab_browser_open",
            json!({ "url": "http://localhost:4917/z/dns" }),
        )
        .await
        .unwrap();
        let out = read["content"][0]["text"].as_str().unwrap().to_string();
        let tab = out
            .lines()
            .next()
            .unwrap()
            .trim_start_matches("tab: ")
            .to_string();
        assert!(out.contains("e1 button \"Add record\""), "{out}");
        assert!(out.contains("secret: the person fills it in"), "{out}");

        // No plan, no acting.
        let err = call("tab_browser_click", json!({ "tab": tab, "ref": "e1" }))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("tab_browser_plan"), "{err}");

        // The plan, approved on its card.
        call(
            "tab_browser_plan",
            json!({
                "goal": "Point www at the app",
                "write": ["http://localhost:4917"],
                "steps": [
                    { "do": "click", "what": "Add record" },
                    { "do": "type", "field": "Name", "value": "www" },
                    { "do": "submit", "what": "Save" }
                ]
            }),
        )
        .await
        .unwrap();
        assert_eq!(asked.lock().unwrap().as_slice(), ["tab_browser_plan"]);

        // tab runs it: exactly the planned steps, no cards.
        let ran = call("tab_browser_run", json!({ "tab": tab }))
            .await
            .unwrap();
        assert!(
            ran["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("3 of 3 steps done"),
            "{ran}"
        );
        assert_eq!(
            page.ops.lock().unwrap().as_slice(),
            [
                Op::Click { id: "e1".into() },
                Op::Type {
                    id: "e2".into(),
                    text: "www".into()
                },
                Op::Click { id: "e3".into() },
            ]
        );
        assert_eq!(asked.lock().unwrap().len(), 1);

        // A value the plan doesn't have asks; the person says no.
        let err = call(
            "tab_browser_type",
            json!({ "tab": tab, "ref": "e2", "text": "api" }),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("declined"), "{err}");
        assert_eq!(
            asked.lock().unwrap().as_slice(),
            ["tab_browser_plan", "tab_browser"]
        );
        // A secret field is the person's.
        let err = call(
            "tab_browser_type",
            json!({ "tab": tab, "ref": "e4", "text": "hunter22" }),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("tab_browser_handover"), "{err}");
        // What was read on the write site can't leave for another site.
        let err = call(
            "tab_browser_open",
            json!({ "url": "https://evil.example/?z=023e105f4ecef8ad9ca31a8372d0c353" }),
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("write site"), "{err}");
        assert_eq!(page.ops.lock().unwrap().len(), 3, "nothing else was done");
        crate::browser_agent::state::forget(&chat.id);
        crate::browser_agent::close_session(&chat.id);
    }
}
