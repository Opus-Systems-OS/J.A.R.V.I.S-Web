//! `/mcp`: a remote MCP server (Streamable HTTP) for Claude Duet. It acts as
//! the owner's profile and reaches what the HUD reaches: the fleet (start,
//! check, message and interrupt sessions — `blueweb-client` builds websites,
//! `jarvis` is Jarvis), reminders, notes and tasks, and Projects files.
//!
//! The tool list is closed (a test pins it). Nothing here manages keys,
//! agents, environments or caps; API paths are fixed, and the only tool
//! input that reaches one is a session id checked to be `[A-Za-z0-9_-]+`.
//! The caller is proven by one bearer token (`MCP_TOKEN_FILE`), checked in
//! constant time before rmcp ever sees the request.

use crate::config::Profile;
use crate::credits::api_call;
use crate::projects::{self, WriteFile};
use crate::reminders::{self, NewNote, NewReminder};
use crate::AppState;
use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{tool, tool_handler, tool_router, ServerHandler};
use schemars::JsonSchema;
use secrecy::{ExposeSecret, SecretString};
use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

/// Sessions started from here say so (`iron_fleet_client` on the session).
const CLIENT: &str = "duet";
/// The largest file `read_file` hands back as text.
const MAX_READ_BYTES: usize = 1024 * 1024;

type Out = std::result::Result<String, String>;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct StartSessionArgs {
    /// Agent slug from `list_agents`: e.g. "blueweb-client" to build or change
    /// a website, "jarvis" to talk to Jarvis.
    pub agent_slug: String,
    /// The task, as the agent's first message.
    pub task: String,
    /// Environment slug; omit for the agent's default.
    #[serde(default)]
    pub environment: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SessionIdArgs {
    /// A session id from `start_session`, e.g. "sesn_...".
    pub session_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SendMessageArgs {
    pub session_id: String,
    /// The message; resumes an idle session.
    pub text: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct IdArgs {
    pub id: i64,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct RepoArgs {
    /// Repo owner, as `list_projects` gives it.
    pub owner: String,
    pub repo: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ReadFileArgs {
    pub owner: String,
    pub repo: String,
    /// A path `list_files` listed.
    pub path: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WriteFileArgs {
    pub owner: String,
    pub repo: String,
    /// Path inside the repo; created or replaced.
    pub path: String,
    /// The whole file, as text (at most 1 MB).
    pub content: String,
    /// Commit message; a default one otherwise.
    #[serde(default)]
    pub message: Option<String>,
}

fn session_id(id: &str) -> std::result::Result<&str, String> {
    let ok = !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(id)
    } else {
        Err("invalid session_id".to_owned())
    }
}

/// `POST /v1/sessions`, tagged as Duet's.
fn start_body(args: StartSessionArgs) -> Value {
    let mut body = json!({ "agent_slug": args.agent_slug, "task": args.task, "client": CLIENT });
    if let Some(env) = args.environment.filter(|e| !e.trim().is_empty()) {
        body["environment"] = json!(env);
    }
    body
}

/// What `get_session` returns: the fields worth acting on and the latest
/// reply, not the raw session (which embeds the agent's whole definition).
/// Same shape as Iron-Fleet mcp-fleet's `get_session_status`. `latest` is
/// the newest `agent.message`; `newest` the newest of that or
/// `session.error`, which says the last turn died instead of answering.
fn session_view(session: &Value, latest: &Value, newest: &Value) -> Value {
    let last_error = newest["data"]
        .as_array()
        .and_then(|d| d.first())
        .filter(|ev| ev["type"] == "session.error")
        .map(|ev| {
            let kind = ev["error"]["type"].as_str().unwrap_or("error");
            match ev["error"]["message"].as_str().map(str::trim) {
                Some(m) if !m.is_empty() => format!("{kind}: {m}"),
                _ => kind.to_owned(),
            }
        });
    let last_reply = latest["data"]
        .as_array()
        .and_then(|d| d.first())
        .and_then(|ev| ev["content"].as_array())
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());
    json!({
        "session_id": session["id"],
        "status": session["status"],
        "title": session["title"],
        "agent_slug": session["metadata"]["iron_fleet_agent"],
        "environment": session["metadata"]["iron_fleet_environment"],
        "cap_cents": session["budget"]["max_list_cost"]["amount"],
        "spent_cents": session["usage"]["list_cost"]["amount"],
        "created_at": session["created_at"],
        "updated_at": session["updated_at"],
        "last_reply": last_reply,
        "last_error": last_error,
        "console_url": session["console_url"],
    })
}

fn text(v: impl serde::Serialize) -> Out {
    serde_json::to_string(&v).map_err(|e| e.to_string())
}

fn err(e: crate::error::Error) -> String {
    e.to_string()
}

#[derive(Clone)]
pub struct DuetServer {
    state: AppState,
    // Read by the code `tool_handler` generates, which rustc doesn't see.
    #[allow(dead_code)]
    tool_router: ToolRouter<Self>,
}

impl DuetServer {
    pub fn new(state: AppState) -> Self {
        DuetServer {
            state,
            tool_router: Self::tool_router(),
        }
    }

    fn owner(&self) -> &Profile {
        self.state.config.owner()
    }

    async fn api(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Out {
        let id = format!("req_mcp{}", crate::hex(&crate::random_bytes::<8>()));
        api_call(&self.state, &id, method, path, body)
            .await
            .map(|v| v.to_string())
    }

    async fn api_json(&self, path: &str) -> std::result::Result<Value, String> {
        let id = format!("req_mcp{}", crate::hex(&crate::random_bytes::<8>()));
        api_call(&self.state, &id, reqwest::Method::GET, path, None).await
    }
}

#[tool_router]
impl DuetServer {
    #[tool(
        description = "List the fleet's agents: slug, purpose, per-session cost cap, default environment."
    )]
    async fn list_agents(&self) -> Out {
        self.api(reqwest::Method::GET, "/v1/fleet/agents", None)
            .await
    }

    #[tool(
        description = "Start a session for an agent with a task: \"blueweb-client\" builds and ships websites, \"jarvis\" is Jarvis himself. The agent's cost cap applies and cannot be changed here. Returns the session id; follow it with get_session."
    )]
    async fn start_session(&self, Parameters(args): Parameters<StartSessionArgs>) -> Out {
        self.api(
            reqwest::Method::POST,
            "/v1/sessions",
            Some(&start_body(args)),
        )
        .await
    }

    #[tool(
        description = "A session's status (running/idle/terminated), spend against its cap in cents, its latest reply (last_reply), and last_error if its last turn died on an error. Poll this to read what an agent or Jarvis said."
    )]
    async fn get_session(&self, Parameters(args): Parameters<SessionIdArgs>) -> Out {
        let id = session_id(&args.session_id)?;
        let (s, l, n) = (
            format!("/v1/sessions/{id}"),
            format!("/v1/sessions/{id}/events?order=desc&types=agent.message&limit=1"),
            format!(
                "/v1/sessions/{id}/events?order=desc&types=agent.message,session.error&limit=1"
            ),
        );
        let (session, latest, newest) =
            tokio::try_join!(self.api_json(&s), self.api_json(&l), self.api_json(&n))?;
        text(session_view(&session, &latest, &newest))
    }

    #[tool(
        description = "Send a message to a session (resumes it if idle). Then poll get_session for the reply."
    )]
    async fn send_message(&self, Parameters(args): Parameters<SendMessageArgs>) -> Out {
        let id = session_id(&args.session_id)?;
        let body = json!({ "task": args.text });
        self.api(
            reqwest::Method::POST,
            &format!("/v1/sessions/{id}/events"),
            Some(&body),
        )
        .await
    }

    #[tool(description = "Stop a session's in-flight work without ending the session.")]
    async fn interrupt_session(&self, Parameters(args): Parameters<SessionIdArgs>) -> Out {
        let id = session_id(&args.session_id)?;
        self.api(
            reqwest::Method::POST,
            &format!("/v1/sessions/{id}/interrupt"),
            None,
        )
        .await
    }

    #[tool(description = "Mr. Walker's pending reminders (the HUD speaks them when due).")]
    async fn list_reminders(&self) -> Out {
        text(reminders::pending(&self.state, self.owner()).map_err(err)?)
    }

    #[tool(
        description = "Set a reminder. `at` is RFC 3339 with his UTC offset, e.g. 2026-09-29T09:00:00-07:00, at most a year ahead. Optional `repeat`: daily, weekdays, weekly:1,3,5 (0 = Sunday) or every:N (days)."
    )]
    async fn add_reminder(&self, Parameters(req): Parameters<NewReminder>) -> Out {
        text(reminders::add(&self.state, self.owner(), req).map_err(err)?)
    }

    #[tool(description = "Cancel a pending reminder by id.")]
    async fn cancel_reminder(&self, Parameters(args): Parameters<IdArgs>) -> Out {
        text(reminders::close(&self.state, self.owner(), args.id, false).map_err(err)?)
    }

    #[tool(description = "Mr. Walker's open notes and tasks.")]
    async fn list_notes(&self) -> Out {
        text(reminders::open_notes(&self.state, self.owner()).map_err(err)?)
    }

    #[tool(
        description = "Take a note or add a task (kind \"note\" or \"task\"; 1–300 characters)."
    )]
    async fn add_note(&self, Parameters(req): Parameters<NewNote>) -> Out {
        text(reminders::take_note(&self.state, self.owner(), req).map_err(err)?)
    }

    #[tool(description = "Close (complete) a note or task by id.")]
    async fn close_note(&self, Parameters(args): Parameters<IdArgs>) -> Out {
        text(reminders::finish_note(&self.state, self.owner(), args.id).map_err(err)?)
    }

    #[tool(
        description = "Mr. Walker's projects: his GitHub repos (his and the Opus-Systems-OS org's) and his Jarvis projects."
    )]
    async fn list_projects(&self) -> Out {
        let p = self.owner();
        let local = self.state.db.projects(&p.id).map_err(|e| e.to_string())?;
        let (github, github_error) = match projects::listing(&self.state, p).await {
            Ok(g) => (Some(g), None),
            Err(e) => (None, Some(e.to_string())),
        };
        text(projects::Listing {
            github,
            github_error,
            local,
        })
    }

    #[tool(description = "Every file in a repo on its default branch (path and size).")]
    async fn list_files(&self, Parameters(args): Parameters<RepoArgs>) -> Out {
        let p = self.owner();
        let r = projects::repo(&self.state, p, &args.owner, &args.repo)
            .await
            .map_err(err)?;
        text(projects::tree_of(&self.state, p, &r).await.map_err(err)?)
    }

    #[tool(description = "Read one text file (at most 1 MB) from a repo's default branch.")]
    async fn read_file(&self, Parameters(args): Parameters<ReadFileArgs>) -> Out {
        let bytes = projects::read(
            &self.state,
            self.owner(),
            &args.owner,
            &args.repo,
            &args.path,
        )
        .await
        .map_err(err)?;
        if bytes.len() > MAX_READ_BYTES {
            return Err("that file is over 1 MB".to_owned());
        }
        String::from_utf8(bytes).map_err(|_| "that file is not text".to_owned())
    }

    #[tool(
        description = "Create or replace one text file in a repo, as one commit on its default branch."
    )]
    async fn write_file(&self, Parameters(args): Parameters<WriteFileArgs>) -> Out {
        let req = WriteFile {
            path: args.path,
            content: args.content,
            message: args.message,
        };
        text(
            projects::write(&self.state, self.owner(), &args.owner, &args.repo, req)
                .await
                .map_err(err)?,
        )
    }
}

#[tool_handler]
impl ServerHandler for DuetServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(
            "J.A.R.V.I.S. for Mr. Walker. Fleet: start_session runs an agent (blueweb-client builds \
             websites; jarvis is Jarvis — to talk to him, start a jarvis session or send_message to \
             one), then poll get_session for its reply. Also his reminders, notes and tasks, and \
             his GitHub projects' files. No tool creates agents or changes a cost cap.",
        )
    }
}

/// The `/mcp` service, for `config.public_origin`'s host (and localhost).
/// Stateless JSON responses: nothing to lose on a restart.
pub fn service(state: AppState) -> StreamableHttpService<DuetServer, LocalSessionManager> {
    let mut hosts = vec!["localhost".to_owned(), "127.0.0.1".to_owned()];
    if let Some(host) = state
        .config
        .public_origin
        .split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or(rest).to_owned())
    {
        hosts.push(host);
    }
    StreamableHttpService::new(
        move || Ok(DuetServer::new(state.clone())),
        Default::default(),
        StreamableHttpServerConfig::default()
            .with_allowed_hosts(hosts)
            .with_legacy_session_mode(false)
            .with_json_response(true),
    )
}

/// `Authorization: Bearer <MCP_TOKEN>`, compared in constant time.
pub async fn require_bearer(
    State(expected): State<SecretString>,
    req: Request,
    next: Next,
) -> std::result::Result<Response, StatusCode> {
    let presented = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or("");
    let expected = expected.expose_secret().as_bytes();
    let ok = presented.len() == expected.len() && bool::from(presented.as_bytes().ct_eq(expected));
    if !ok {
        return Err(StatusCode::UNAUTHORIZED);
    }
    Ok(next.run(req).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The closed list. Adding a tool here is a decision, not a refactor.
    #[test]
    fn exactly_these_tools() {
        let mut names: Vec<String> = DuetServer::tool_router()
            .list_all()
            .into_iter()
            .map(|t| t.name.to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "add_note",
                "add_reminder",
                "cancel_reminder",
                "close_note",
                "get_session",
                "interrupt_session",
                "list_agents",
                "list_files",
                "list_notes",
                "list_projects",
                "list_reminders",
                "read_file",
                "send_message",
                "start_session",
                "write_file",
            ]
        );
    }

    #[test]
    fn session_ids_are_path_safe_only() {
        assert!(session_id("sesn_014mScwJSHMwi4xXjX26RGEs").is_ok());
        assert!(session_id("").is_err());
        assert!(session_id("sesn_1/../keys").is_err());
        assert!(session_id("sesn_1?x=1").is_err());
    }

    #[test]
    fn started_sessions_are_duets_and_skip_an_empty_environment() {
        let body = start_body(StartSessionArgs {
            agent_slug: "blueweb-client".into(),
            task: "a site".into(),
            environment: Some(" ".into()),
        });
        assert_eq!(body["client"], "duet");
        assert!(body.get("environment").is_none());
    }

    #[test]
    fn session_view_reports_reply_and_error() {
        let v = session_view(
            &json!({"id": "sesn_1", "status": "idle", "agent": {"system": "SECRET"}}),
            &json!({"data": [{"type": "agent.message", "content": [{"type": "text", "text": "Done."}]}]}),
            &json!({"data": [{"type": "session.error", "error": {"type": "billing_error", "message": "low"}}]}),
        );
        assert_eq!(v["last_reply"], "Done.");
        assert_eq!(v["last_error"], "billing_error: low");
        assert!(!v.to_string().contains("SECRET"));
    }
}
