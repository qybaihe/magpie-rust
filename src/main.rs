mod background;
mod bridge;
mod clients;
mod gate;
mod paths;
mod routes;
mod setup;
mod sse;
mod status;
mod task;
mod usage;

use std::{
    collections::HashMap,
    error::Error,
    net::SocketAddr,
    process::ExitCode,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::{Body, Bytes, to_bytes},
    extract::{Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use clap::{Args, Parser, Subcommand, error::ErrorKind};
use futures_util::{Stream, StreamExt, pin_mut};
use http_body_util::LengthLimitError;
use reqwest::Url;
use serde_json::json;
use sha2::{Digest, Sha256};

const QUICK_START: &str = "\
Quick start:
  kestrel init --upstream http://127.0.0.1:8080   # writes the config file and client snippets
  kestrel serve                                   # listens on 127.0.0.1:8787
  ANTHROPIC_BASE_URL=http://127.0.0.1:8787 claude

Settings come from flags, then KESTREL_* environment variables, then the
config file (KESTREL_CONFIG, default ~/.config/kestrel/kestrel.env).";

/// Local gateway for Claude Code, Codex, and OpenCode: request budgets,
/// duplicate-request blocking, and SSE stream checks with explicit upstream routing.
#[derive(Parser)]
#[command(version, after_help = QUICK_START)]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Isolate gateway and client configuration under this directory.
    #[arg(long, global = true, env = "KESTREL_HOME")]
    home: Option<std::path::PathBuf>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the gateway in the foreground.
    #[command(after_help = QUICK_START)]
    Serve(Config),
    /// Start the configured gateway in the background.
    Up,
    /// Stop only the managed gateway.
    Down,
    /// Show gateway, client and recent traffic information.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Write a config file plus Codex and OpenCode snippets that point at Kestrel.
    Init(setup::Init),
    /// Back up client files and set local API endpoints.
    Connect(clients::Client),
    /// Restore client files if they have not changed since connect.
    Disconnect(clients::Client),
    /// Diagnose client wiring, configuration, port and TCP reachability.
    Doctor {
        #[arg(long)]
        clients_only: bool,
        /// Test an unsaved set of URLs instead of the saved routes.
        #[arg(long, requires = "upstream")]
        preview: bool,
        #[arg(long,value_parser=upstream_url,requires="preview")]
        upstream: Option<Url>,
        #[command(flatten)]
        routes: routes::Routes,
    },
    /// Replace only the routing section of an existing configuration.
    Configure {
        #[arg(long,value_parser=upstream_url)]
        upstream: Url,
        #[command(flatten)]
        routes: routes::Routes,
    },
}

#[derive(Args)]
struct Config {
    /// Address to listen on. Keep it on 127.0.0.1: Kestrel has no client authentication.
    #[arg(long, env = "KESTREL_LISTEN", default_value = "127.0.0.1:8787")]
    listen: SocketAddr,
    /// Base URL of the OpenAI- or Anthropic-compatible API, without /v1
    /// (for example https://api.anthropic.com or http://127.0.0.1:8080).
    #[arg(long, env = "KESTREL_UPSTREAM", value_parser = upstream_url)]
    upstream: Url,
    #[command(flatten)]
    routes: routes::Routes,
    /// Largest request body, in bytes, forwarded in a single request.
    #[arg(long, env = "KESTREL_MAX_REQUEST_BYTES", default_value_t = 1_048_576, value_parser = clap::value_parser!(u64).range(1..=67_108_864))]
    max_request_bytes: u64,
    /// Requests allowed per X-Kestrel-Task-Id.
    #[arg(long, env = "KESTREL_MAX_TASK_REQUESTS", default_value_t = 32, value_parser = clap::value_parser!(u32).range(1..))]
    max_task_requests: u32,
    /// Total request-body bytes allowed per X-Kestrel-Task-Id.
    #[arg(long, env = "KESTREL_MAX_TASK_INPUT_BYTES", default_value_t = 8_388_608, value_parser = clap::value_parser!(u64).range(1..=1_099_511_627_776))]
    max_task_input_bytes: u64,
    /// Window for counting identical requests, in milliseconds. 0 disables duplicate blocking.
    #[arg(long, env = "KESTREL_DUPLICATE_WINDOW_MS", default_value_t = 2_000)]
    duplicate_window_ms: u64,
    /// Identical requests allowed inside the duplicate window.
    #[arg(long, env = "KESTREL_MAX_IDENTICAL_REQUESTS", default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
    max_identical_requests: u32,
    /// Private directory shared with the optional companion. Missing gate file blocks requests.
    #[arg(long)]
    control_dir: Option<std::path::PathBuf>,
    /// Allow keyed writes to fail over only when every target shares deduplication.
    #[arg(long, env = "KESTREL_SHARED_IDEMPOTENCY")]
    shared_idempotency: bool,
    /// Upper bound on connection attempts per request.
    #[arg(long, env = "KESTREL_MAX_ATTEMPTS", default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=10))]
    max_attempts: u32,
    /// Retries after an upstream connection failure. HTTP errors are never retried.
    #[arg(long, env = "KESTREL_RETRIES", default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=9))]
    retries: u32,
    /// Independent API key used only when forwarding to an Anthropic upstream.
    #[arg(long, env = "KESTREL_ANTHROPIC_API_KEY", hide_env_values = true)]
    anthropic_api_key: Option<String>,
    /// Independent API key used only when forwarding to an OpenAI upstream.
    #[arg(long, env = "KESTREL_OPENAI_API_KEY", hide_env_values = true)]
    openai_api_key: Option<String>,
}

fn upstream_url(input: &str) -> Result<Url, String> {
    let url = Url::parse(input).map_err(|err| err.to_string())?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(
            "expected an http:// or https:// base URL such as http://127.0.0.1:8080, without credentials, query, or fragment"
                .into(),
        );
    }
    if url.path().trim_end_matches('/').ends_with("/v1") {
        return Err(format!(
            "drop the trailing /v1: clients already send /v1/... paths, so use {}",
            url.as_str().trim_end_matches('/').trim_end_matches("/v1")
        ));
    }
    Ok(url)
}

struct Gateway {
    gate: Option<tokio::sync::watch::Receiver<gate::Gate>>,
    config: Config,
    listen: SocketAddr,
    started: Instant,
    client: reqwest::Client,
    tasks: Arc<task::Ledger>,
    recent: Mutex<HashMap<[u8; 32], (Instant, u32)>>,
    requests: status::Recent,
    health: Vec<Arc<status::Health>>,
    history: Mutex<routes::History>,
}

fn main() -> ExitCode {
    // Resolve the isolation root before reading any settings.
    let mut args = std::env::args_os().skip(1);
    let mut home = std::env::var_os("KESTREL_HOME");
    let mut subcommand = None;
    let mut preview = false;
    while let Some(arg) = args.next() {
        if arg == "--home" {
            let Some(path) = args.next() else {
                return fatal("missing --home directory");
            };
            home = Some(path);
        } else if let Some(value) = arg.to_str().and_then(|v| v.strip_prefix("--home=")) {
            home = Some(value.into());
        } else if arg == "--preview" {
            preview = true;
        } else if subcommand.is_none() {
            subcommand = Some(arg);
        }
    }
    if let Some(home) = home {
        if home.is_empty() {
            return fatal("empty --home");
        }
        // SAFETY: this runs before creating threads, as below.
        unsafe {
            for k in setup::KEYS {
                std::env::remove_var(k);
            }
            std::env::set_var(
                "KESTREL_CONFIG",
                std::path::PathBuf::from(home).join(".config/kestrel/kestrel.env"),
            );
        }
    }
    let cmd = subcommand.as_deref().and_then(|s| s.to_str());
    let replace = cmd == Some("configure") || (cmd == Some("doctor") && preview);
    let config = if matches!(cmd, Some("configure" | "disconnect" | "down")) {
        None
    } else {
        match setup::load() {
            Ok(config) => config,
            Err(err) => return fatal(&err),
        }
    };
    if replace {
        // SAFETY: no runtime or threads exist at this point.
        unsafe {
            for key in setup::ROUTE_KEYS {
                std::env::remove_var(key);
            }
        }
    }
    let config_file = config.map(|(path, settings)| {
        for (key, value) in settings {
            if replace && setup::ROUTE_KEYS.contains(&key.as_str()) {
                continue;
            }
            // SAFETY: no other threads exist yet; the runtime starts below.
            unsafe { std::env::set_var(key, value) };
        }
        path
    });
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err)
            if err.kind() == ErrorKind::MissingRequiredArgument
                && err.to_string().contains("--upstream") =>
        {
            let place = setup::config_path().map_or_else(
                || "a config file".to_owned(),
                |path| path.display().to_string(),
            );
            return fatal(&format!(
                "no upstream configured. Run `kestrel init --upstream <URL>` to write {place}, \
                 or pass --upstream <URL>, or set KESTREL_UPSTREAM."
            ));
        }
        Err(err) => err.exit(),
    };
    let done = |r: Result<(), String>| match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fatal(&e),
    };
    match cli.command {
        Command::Up | Command::Down | Command::Status { .. } => {
            done(background::run(cli.command, cli.home).map_err(|e| e.to_string()))
        }
        Command::Connect(c) => done(clients::run(cli.home, Some((c, true)), false)),
        Command::Disconnect(c) => done(clients::run(cli.home, Some((c, false)), false)),
        Command::Doctor {
            clients_only,
            upstream,
            routes,
            ..
        } => {
            if let Some(url) = upstream {
                // SAFETY: the CLI has not started the runtime yet.
                unsafe {
                    std::env::set_var("KESTREL_UPSTREAM", url.as_str());
                    for (key, value) in setup::parse(&routes.settings()).expect("validated routes")
                    {
                        std::env::set_var(key, value);
                    }
                }
            }
            done(clients::run(cli.home, None, clients_only))
        }
        Command::Configure { upstream, routes } => done(setup::configure(upstream, routes)),
        Command::Init(args) => match setup::init(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => fatal(&err),
        },
        Command::Serve(config) => {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime");
            match runtime.block_on(serve(config, config_file)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(err) => fatal(&err.to_string()),
            }
        }
    }
}

fn fatal(message: &str) -> ExitCode {
    eprintln!("kestrel: {message}");
    ExitCode::FAILURE
}

async fn serve(
    config: Config,
    config_file: Option<std::path::PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let _managed = background::running_lock()?;
    let listener = match tokio::net::TcpListener::bind(config.listen).await {
        Ok(listener) => listener,
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse => {
            return Err(format!(
                "{} is already in use, probably by another kestrel. Stop it, or pick a free port with --listen 127.0.0.1:<port> (or KESTREL_LISTEN).",
                config.listen
            )
            .into());
        }
        Err(err) => return Err(format!("cannot listen on {}: {err}", config.listen).into()),
    };
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .build()?;
    let address = listener.local_addr()?;
    let state = Arc::new(Gateway {
        gate: config.control_dir.as_deref().map(gate::watch),
        health: config
            .targets(None)
            .iter()
            .map(|_| Arc::default())
            .collect(),
        config,
        listen: address,
        started: Instant::now(),
        client,
        tasks: Arc::default(),
        recent: Mutex::new(HashMap::new()),
        requests: status::Recent::default(),
        history: Mutex::default(),
    });
    eprintln!(
        "{}",
        json!({
            "event": "listening",
            "address": address,
            "upstream": state.config.upstream.origin().ascii_serialization(),
            "config_file": config_file,
            "message": format!(
                "Kestrel is forwarding http://{address} to {}. Point clients at http://{address}.",
                state.config.upstream.origin().ascii_serialization().trim_end_matches('/')
            ),
        })
    );
    for (health, url) in state.health.iter().zip(state.config.targets(None)) {
        tokio::spawn(Arc::clone(health).watch(url.clone()));
    }
    let app = Router::new()
        .route("/healthz", get(|| async { "ok\n" }))
        .route("/kestrel/status", get(status::handler))
        .fallback(logged_proxy)
        .with_state(state);
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(background::shutdown())
    .await?;
    Ok(())
}

fn public_path(path: &str) -> &str {
    match path {
        "/v1/messages"
        | "/bridge/v1/messages"
        | "/bridge/v1/chat/completions"
        | "/bridge/v1/responses"
        | "/v1/chat/completions"
        | "/v1/responses"
        | "/v1/models" => path,
        _ => "/other",
    }
}
fn log(route: &str, status: StatusCode, estimate: u64, attempts: u32, reason: Option<&str>) {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    eprintln!(
        "{}",
        json!({
            "event": "request",
            "time_unix_ms": time.as_millis(),
            "route": public_path(route),
            "status": status.as_u16(),
            "estimate_bytes": estimate,
            "attempts": attempts,
            "reason": reason,
        })
    );
}

/// Status for requests Kestrel itself refuses (budgets, duplicates, bad task IDs).
///
/// Claude Code, Codex, and OpenCode all print `error.message` for a 400 and
/// stop. With 429 they treat the refusal as an upstream rate limit: Codex hides
/// the message and OpenCode keeps retrying.
const REJECTED: StatusCode = StatusCode::BAD_REQUEST;

/// Explains a rejection in one sentence that tells the user what to change.
fn message(reason: &str, estimate: u64, limit: u64) -> String {
    let text = match reason {
        "request_bytes_exceeded" => format!(
            "request body is {estimate} bytes, over the per-request limit of {limit}. Restart kestrel with a larger --max-request-bytes (or KESTREL_MAX_REQUEST_BYTES)."
        ),
        "task_requests_exceeded" => format!(
            "this task already used its {limit} requests. Start a new X-Kestrel-Task-Id, or restart kestrel with a larger --max-task-requests."
        ),
        "task_input_bytes_exceeded" => format!(
            "this task would reach {estimate} request-body bytes, over its limit of {limit}. Start a new X-Kestrel-Task-Id, or restart kestrel with a larger --max-task-input-bytes."
        ),
        "duplicate_request" => format!(
            "identical request #{estimate} inside the duplicate window (limit {limit}). The client looks stuck in a retry loop. Change the prompt, wait for --duplicate-window-ms, or raise --max-identical-requests."
        ),
        "duplicate_tracker_capacity" => format!(
            "already tracking {limit} distinct recent requests. Wait for --duplicate-window-ms to pass, or set --duplicate-window-ms 0 to disable duplicate blocking."
        ),
        "task_tracker_capacity" => format!(
            "already tracking {limit} tasks. Restart kestrel to clear task budgets, or send requests without X-Kestrel-Task-Id."
        ),
        "upstream_connect_failed" => format!(
            "could not connect to the upstream after {estimate} attempt(s). Check that --upstream is correct and the upstream is running."
        ),
        "upstream_request_failed" => "the upstream request failed before a response arrived. Check the upstream and the --upstream URL.".to_owned(),
        "request_body_error" => "the request body could not be read.".to_owned(),
        "invalid_task_id" => "X-Kestrel-Task-Id must be sent once, as 1-64 characters of A-Z, a-z, 0-9, '.', '_' or '-'.".to_owned(),
        "unsupported_sse_encoding" => "the upstream compressed an SSE stream, which Kestrel cannot inspect. Disable compression on the upstream.".to_owned(),
        other => other.to_owned(),
    };
    format!("Kestrel: {text}")
}

/// Builds a rejection that Anthropic and OpenAI SDK clients both display.
///
/// The body is shaped like an Anthropic error and also carries the OpenAI
/// `error.message` and `error.code` fields, plus Kestrel's machine-readable
/// `reason`, `estimate`, `limit`, and `unit`. `x-should-retry: false` tells
/// Stainless-based SDKs not to retry.
fn failure(status: StatusCode, reason: &str, estimate: u64, limit: u64, unit: &str) -> Response {
    let error_type = if status == StatusCode::BAD_GATEWAY {
        "api_error"
    } else {
        "invalid_request_error"
    };
    let mut response = (
        status,
        [("x-should-retry", "false")],
        Json(json!({"type": "error", "error": {
            "type": error_type,
            "code": reason,
            "message": message(reason, estimate, limit),
            "reason": reason,
            "estimate": estimate,
            "limit": limit,
            "unit": unit,
        }})),
    )
        .into_response();
    response
        .extensions_mut()
        .insert(status::Rejected(static_reason(reason)));
    response
}

/// Maps a rejection reason to its `'static` name for the request log.
fn static_reason(reason: &str) -> &'static str {
    const REASONS: &[&str] = &[
        "request_bytes_exceeded",
        "task_requests_exceeded",
        "task_input_bytes_exceeded",
        "duplicate_request",
        "duplicate_tracker_capacity",
        "task_tracker_capacity",
        "upstream_connect_failed",
        "upstream_request_failed",
        "request_body_error",
        "invalid_task_id",
        "unsupported_sse_encoding",
    ];
    REASONS
        .iter()
        .find(|known| **known == reason)
        .copied()
        .unwrap_or("rejected")
}

/// Forwards a request and records it (without query string or body) for
/// `/kestrel/status`. Duration is time until response headers are ready.
async fn logged_proxy(State(state): State<Arc<Gateway>>, request: Request) -> Response {
    let started = Instant::now();
    let method = request.method().as_str().to_owned();
    let path = public_path(request.uri().path()).to_owned();
    let task = task::identify(request.headers())
        .ok()
        .flatten()
        .map(|(_, id)| id);
    let response = gate::forward(Arc::clone(&state), request).await;
    let reason = response
        .extensions()
        .get::<status::Rejected>()
        .map(|rejected| rejected.0);
    state
        .requests
        .push(&method, &path, response.status(), started, reason, task);
    response
}

fn body_failure(
    route: &str,
    status: StatusCode,
    reason: &str,
    estimate: u64,
    limit: u64,
) -> Response {
    log(route, status, estimate, 0, Some(reason));
    failure(status, reason, estimate, limit, "bytes")
}

impl Gateway {
    fn duplicate_key(
        &self,
        method: &Method,
        uri: &str,
        headers: &HeaderMap,
        body: &Bytes,
        task: Option<&[u8; 32]>,
    ) -> Option<[u8; 32]> {
        (self.config.duplicate_window_ms != 0).then(|| {
            digest(&[
                method.as_str().as_bytes(),
                uri.as_bytes(),
                &task::credentials(headers),
                task.map_or(&[][..], |key| key.as_slice()),
                body.as_ref(),
            ])
        })
    }

    fn check_duplicate(&self, key: Option<[u8; 32]>) -> Result<(), task::Rejection> {
        let Some(key) = key else { return Ok(()) };
        let now = Instant::now();
        let window = Duration::from_millis(self.config.duplicate_window_ms);
        let limit = self.config.max_identical_requests;
        let mut recent = self.recent.lock().expect("duplicate tracker poisoned");
        recent.retain(|_, (first_seen, _)| now.saturating_duration_since(*first_seen) < window);
        const CAPACITY: usize = 4096;
        if recent.len() == CAPACITY && !recent.contains_key(&key) {
            return Err((
                "duplicate_tracker_capacity",
                (CAPACITY + 1) as u64,
                CAPACITY as u64,
                "requests",
            ));
        }
        let (_, seen) = recent.entry(key).or_insert((now, 0));
        if *seen >= limit {
            return Err((
                "duplicate_request",
                u64::from(*seen) + 1,
                u64::from(limit),
                "requests",
            ));
        }
        *seen += 1;
        Ok(())
    }

    /// Un-counts a request that never reached the upstream, so a client that
    /// retries a connect failure sees the upstream error, not `duplicate_request`.
    fn release_duplicate(&self, key: Option<[u8; 32]>) {
        let Some(key) = key else { return };
        let mut recent = self.recent.lock().expect("duplicate tracker poisoned");
        if let Some((_, seen)) = recent.get_mut(&key) {
            *seen = seen.saturating_sub(1);
        }
    }
}

fn digest(fields: &[&[u8]]) -> [u8; 32] {
    let mut digest = Sha256::new();
    for field in fields {
        digest.update(field.len().to_be_bytes());
        digest.update(field);
    }
    digest.finalize().into()
}

fn end_to_end(headers: &HeaderMap) -> HeaderMap {
    let mut forwarded = headers.clone();
    for name in headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
    {
        forwarded.remove(name.trim());
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        forwarded.remove(name);
    }
    forwarded
}

fn configured_key(key: &Option<String>) -> Option<&str> {
    key.as_deref().map(str::trim).filter(|k| !k.is_empty())
}

fn openai_bridge_headers(
    api_key: &str,
    idem: Option<&axum::http::HeaderValue>,
) -> Option<HeaderMap> {
    let auth: axum::http::HeaderValue = format!("Bearer {api_key}").parse().ok()?;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    headers.insert(header::ACCEPT_ENCODING, "identity".parse().unwrap());
    headers.insert(header::AUTHORIZATION, auth);
    if let Some(i) = idem {
        headers.insert("idempotency-key", i.clone());
    }
    Some(headers)
}

fn anthropic_bridge_headers(
    api_key: &str,
    idem: Option<&axum::http::HeaderValue>,
) -> Option<HeaderMap> {
    let key: axum::http::HeaderValue = api_key.parse().ok()?;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    headers.insert(header::ACCEPT_ENCODING, "identity".parse().unwrap());
    headers.insert("x-api-key", key);
    headers.insert("anthropic-version", "2023-06-01".parse().unwrap());
    if let Some(i) = idem {
        headers.insert("idempotency-key", i.clone());
    }
    Some(headers)
}

struct CrossPlan<'a> {
    target: &'a Url,
    path: &'static str,
    mode: bridge::Mode,
    body: Bytes,
    headers: HeaderMap,
    streaming: bool,
    include_usage: bool,
}

async fn proxy(State(state): State<Arc<Gateway>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    let route = parts.uri.path();
    let path = parts
        .uri
        .path_and_query()
        .map_or("/", |value| value.as_str());
    let task_key = match task::identify(&parts.headers) {
        Ok(key) => key,
        Err(()) => {
            let reason = "invalid_task_id";
            log(route, REJECTED, 0, 0, Some(reason));
            return failure(REJECTED, reason, 0, 64, "characters");
        }
    };
    let limit = state.config.max_request_bytes;
    let declared = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if let Some(size) = declared.filter(|size| *size > limit) {
        return body_failure(route, REJECTED, "request_bytes_exceeded", size, limit);
    }
    let body = match to_bytes(body, limit as usize).await {
        Ok(body) => body,
        Err(err)
            if err
                .source()
                .is_some_and(|source| source.is::<LengthLimitError>()) =>
        {
            return body_failure(route, REJECTED, "request_bytes_exceeded", limit + 1, limit);
        }
        Err(_) => {
            return body_failure(
                route,
                StatusCode::BAD_REQUEST,
                "request_body_error",
                0,
                limit,
            );
        }
    };
    let estimate = body.len() as u64;
    let duplicate_key = state.duplicate_key(
        &parts.method,
        path,
        &parts.headers,
        &body,
        task_key.as_ref().map(|(key, _)| key),
    );
    let ticket = match state.tasks.admit(
        task_key.as_ref(),
        estimate,
        state.config.max_task_requests.into(),
        state.config.max_task_input_bytes,
        || state.check_duplicate(duplicate_key),
    ) {
        Ok(ticket) => ticket,
        Err((reason, count, cap, unit)) => {
            log(route, REJECTED, estimate, 0, Some(reason));
            return failure(REJECTED, reason, count, cap, unit);
        }
    };

    let mut headers = end_to_end(&parts.headers);
    headers.remove(task::HEADER);
    headers.remove(header::HOST);
    headers.remove(header::CONTENT_LENGTH);
    // Inspect SSE as plain text even if the downstream accepts compression.
    headers.insert(header::ACCEPT_ENCODING, "identity".parse().unwrap());
    let idem = headers.get("idempotency-key").cloned();
    if route.starts_with("/bridge/v1/responses/") {
        let reason = "unsupported_stateful_responses";
        log(route, REJECTED, estimate, 0, Some(reason));
        return bridge::responses_reject(
            reason,
            "stateful response sub-resources (retrieve, delete, cancel, input_items) are not supported by the stateless Responses bridge",
        );
    }
    let explicit_mode = match route {
        "/bridge/v1/messages" => Some(bridge::Mode::MessagesToChat),
        "/bridge/v1/chat/completions" => Some(bridge::Mode::ChatToMessages),
        "/bridge/v1/responses" => Some(bridge::Mode::ResponsesToMessages),
        _ => None,
    };
    let (
        mut active_mode,
        mut req_path,
        mut req_body,
        mut req_headers,
        mut active_streaming,
        mut active_include_usage,
    ) = match explicit_mode {
        Some(bridge::Mode::MessagesToChat) => {
            if parts.method != Method::POST || parts.uri.query().is_some() {
                return bridge::error(REJECTED);
            }
            let Some((converted, streaming)) = bridge::request(&body) else {
                return bridge::error(REJECTED);
            };
            let bridge_headers = if let Some(key) = configured_key(&state.config.openai_api_key) {
                let Some(h) = openai_bridge_headers(key, idem.as_ref()) else {
                    return bridge::error(REJECTED);
                };
                h
            } else {
                let auth = headers.get(header::AUTHORIZATION).cloned();
                let key = headers.get("x-api-key").cloned();
                let mut h = HeaderMap::new();
                h.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
                h.insert(header::ACCEPT_ENCODING, "identity".parse().unwrap());
                if let Some(a) = auth {
                    h.insert(header::AUTHORIZATION, a);
                } else if let Some(k) = key {
                    let Some(a) = k
                        .to_str()
                        .ok()
                        .and_then(|v| format!("Bearer {v}").parse().ok())
                    else {
                        return bridge::error(REJECTED);
                    };
                    h.insert(header::AUTHORIZATION, a);
                }
                if let Some(i) = idem.as_ref() {
                    h.insert("idempotency-key", i.clone());
                }
                h
            };
            (
                Some(bridge::Mode::MessagesToChat),
                "/v1/chat/completions",
                converted,
                bridge_headers,
                streaming,
                false,
            )
        }
        Some(bridge::Mode::ChatToMessages) => {
            if parts.method != Method::POST || parts.uri.query().is_some() {
                return bridge::chat_error(REJECTED);
            }
            let Some((converted, streaming, include_usage)) = bridge::chat_request(&body) else {
                return bridge::chat_error(REJECTED);
            };
            let bridge_headers = if let Some(key) = configured_key(&state.config.anthropic_api_key)
            {
                let Some(h) = anthropic_bridge_headers(key, idem.as_ref()) else {
                    return bridge::chat_error(REJECTED);
                };
                h
            } else if let Some(key) = headers
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                let Some(h) = anthropic_bridge_headers(key, idem.as_ref()) else {
                    return bridge::chat_error(REJECTED);
                };
                h
            } else {
                // Never forward OpenAI Authorization credentials to Anthropic.
                log(
                    route,
                    StatusCode::UNAUTHORIZED,
                    estimate,
                    0,
                    Some("missing_anthropic_credential"),
                );
                return bridge::chat_error(StatusCode::UNAUTHORIZED);
            };
            (
                Some(bridge::Mode::ChatToMessages),
                "/v1/messages",
                converted,
                bridge_headers,
                streaming,
                include_usage,
            )
        }
        Some(bridge::Mode::ResponsesToMessages) => {
            if parts.method != Method::POST || parts.uri.query().is_some() {
                let reason = "unsupported_stateful_responses";
                log(route, REJECTED, estimate, 0, Some(reason));
                return bridge::responses_reject(
                    reason,
                    "only stateless POST /bridge/v1/responses without query parameters is supported",
                );
            }
            let (converted, streaming) = match bridge::responses_request(&body) {
                Ok(parsed) => parsed,
                Err((reason, detail)) => {
                    log(route, REJECTED, estimate, 0, Some(reason));
                    return bridge::responses_reject(reason, detail);
                }
            };
            let bridge_headers = if let Some(key) = configured_key(&state.config.anthropic_api_key)
            {
                let Some(h) = anthropic_bridge_headers(key, idem.as_ref()) else {
                    return bridge::responses_error(REJECTED);
                };
                h
            } else if let Some(key) = headers
                .get("x-api-key")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                let Some(h) = anthropic_bridge_headers(key, idem.as_ref()) else {
                    return bridge::responses_error(REJECTED);
                };
                h
            } else {
                // Never forward OpenAI Authorization credentials to Anthropic.
                log(
                    route,
                    StatusCode::UNAUTHORIZED,
                    estimate,
                    0,
                    Some("missing_anthropic_credential"),
                );
                return bridge::responses_error(StatusCode::UNAUTHORIZED);
            };
            (
                Some(bridge::Mode::ResponsesToMessages),
                "/v1/messages",
                converted,
                bridge_headers,
                streaming,
                false,
            )
        }
        None => (None, path, body, headers, false, false),
    };
    let replay = matches!(parts.method, Method::GET | Method::HEAD)
        || state.config.shared_idempotency
            && idem
                .as_ref()
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| !v.trim().is_empty());
    let attempt_limit = state.config.max_attempts.min(state.config.retries + 1);
    let mut attempts = 0;
    let targets = state.config.targets(Some(if explicit_mode.is_some() {
        req_path
    } else {
        route
    }));
    let cross_plan: Option<CrossPlan<'_>> =
        if explicit_mode.is_none() && parts.method == Method::POST && parts.uri.query().is_none() {
            match route {
                "/v1/chat/completions" => state
                    .config
                    .routes
                    .anthropic_upstream
                    .as_ref()
                    .filter(|url| !targets.contains(url))
                    .and_then(|url| {
                        let key = configured_key(&state.config.anthropic_api_key)?;
                        let ant_headers = anthropic_bridge_headers(key, idem.as_ref())?;
                        let (translated, streaming, include_usage) =
                            bridge::chat_request(&req_body)?;
                        Some(CrossPlan {
                            target: url,
                            path: "/v1/messages",
                            mode: bridge::Mode::ChatToMessages,
                            body: translated,
                            headers: ant_headers,
                            streaming,
                            include_usage,
                        })
                    }),
                "/v1/messages" => state
                    .config
                    .routes
                    .openai_upstream
                    .as_ref()
                    .filter(|url| !targets.contains(url))
                    .and_then(|url| {
                        let key = configured_key(&state.config.openai_api_key)?;
                        let oa_headers = openai_bridge_headers(key, idem.as_ref())?;
                        let (translated, streaming) = bridge::request(&req_body)?;
                        Some(CrossPlan {
                            target: url,
                            path: "/v1/chat/completions",
                            mode: bridge::Mode::MessagesToChat,
                            body: translated,
                            headers: oa_headers,
                            streaming,
                            include_usage: false,
                        })
                    }),
                "/v1/responses" => state
                    .config
                    .routes
                    .anthropic_upstream
                    .as_ref()
                    .filter(|url| !targets.contains(url))
                    .and_then(|url| {
                        let key = configured_key(&state.config.anthropic_api_key)?;
                        let ant_headers = anthropic_bridge_headers(key, idem.as_ref())?;
                        let (translated, streaming) = bridge::responses_request(&req_body).ok()?;
                        Some(CrossPlan {
                            target: url,
                            path: "/v1/messages",
                            mode: bridge::Mode::ResponsesToMessages,
                            body: translated,
                            headers: ant_headers,
                            streaming,
                            include_usage: false,
                        })
                    }),
                _ => None,
            }
        } else {
            None
        };
    let mut index = 0;
    let mut used_cross = false;
    let mut local_attempts = 0;
    let total_targets = targets.len() + usize::from(cross_plan.is_some());
    let upstream = loop {
        let target = if used_cross {
            cross_plan.as_ref().unwrap().target
        } else {
            targets[index]
        };
        let next = if used_cross {
            None
        } else {
            targets
                .get(index + 1)
                .copied()
                .or_else(|| cross_plan.as_ref().map(|plan| plan.target))
        };
        attempts += 1;
        local_attempts += 1;
        let request = state
            .client
            .request(
                parts.method.clone(),
                format!("{}{}", target.as_str().trim_end_matches('/'), req_path),
            )
            .headers(req_headers.clone())
            .body(req_body.clone())
            .send();
        let sent = match tokio::time::timeout(Duration::from_secs(120), request).await {
            Ok(result) => result,
            Err(_) => {
                if let Some(next) = next.filter(|_| replay) {
                    state
                        .history
                        .lock()
                        .unwrap()
                        .change(target, next, "header_timeout");
                    if index + 1 < targets.len() {
                        index += 1;
                    } else if let Some(plan) = cross_plan.as_ref() {
                        used_cross = true;
                        active_mode = Some(plan.mode);
                        active_streaming = plan.streaming;
                        active_include_usage = plan.include_usage;
                        req_path = plan.path;
                        req_body = plan.body.clone();
                        req_headers = plan.headers.clone();
                    }
                    local_attempts = 0;
                    continue;
                }
                log(
                    route,
                    StatusCode::GATEWAY_TIMEOUT,
                    estimate,
                    attempts,
                    Some("header_timeout"),
                );
                if let Some(mode) = active_mode {
                    return bridge::mode_error(mode, StatusCode::GATEWAY_TIMEOUT);
                }
                return failure(
                    StatusCode::GATEWAY_TIMEOUT,
                    "upstream_request_failed",
                    attempts.into(),
                    attempts.into(),
                    "attempts",
                );
            }
        };
        match sent {
            Ok(response) => {
                let (response, reason) = if replay && next.is_some() {
                    routes::classify(response).await
                } else {
                    (response, None)
                };
                if let (Some(next), Some(reason)) = (next, reason) {
                    state.history.lock().unwrap().change(target, next, reason);
                    if index + 1 < targets.len() {
                        index += 1;
                    } else if let Some(plan) = cross_plan.as_ref() {
                        used_cross = true;
                        active_mode = Some(plan.mode);
                        active_streaming = plan.streaming;
                        active_include_usage = plan.include_usage;
                        req_path = plan.path;
                        req_body = plan.body.clone();
                        req_headers = plan.headers.clone();
                    }
                    local_attempts = 0;
                    continue;
                }
                state.history.lock().unwrap().current = Some(target.to_string());
                break response;
            }
            Err(err) if err.is_connect() && local_attempts < attempt_limit => continue,
            Err(err) => {
                if let Some(next) = next
                    && (err.is_connect() || (replay && err.is_timeout()))
                {
                    state.history.lock().unwrap().change(
                        target,
                        next,
                        if err.is_timeout() {
                            "timeout"
                        } else {
                            "connect_failed"
                        },
                    );
                    if index + 1 < targets.len() {
                        index += 1;
                    } else if let Some(plan) = cross_plan.as_ref() {
                        used_cross = true;
                        active_mode = Some(plan.mode);
                        active_streaming = plan.streaming;
                        active_include_usage = plan.include_usage;
                        req_path = plan.path;
                        req_body = plan.body.clone();
                        req_headers = plan.headers.clone();
                    }
                    local_attempts = 0;
                    continue;
                }
                if err.is_connect() {
                    state.release_duplicate(duplicate_key);
                }
                let reason = if err.is_connect() {
                    "upstream_connect_failed"
                } else {
                    "upstream_request_failed"
                };
                log(
                    route,
                    StatusCode::BAD_GATEWAY,
                    estimate,
                    attempts,
                    Some(reason),
                );
                if let Some(mode) = active_mode {
                    return bridge::mode_error(mode, StatusCode::BAD_GATEWAY);
                }
                return failure(
                    StatusCode::BAD_GATEWAY,
                    reason,
                    attempts.into(),
                    u64::from(attempt_limit) * total_targets as u64,
                    "attempts",
                );
            }
        }
    };

    let status = upstream.status();
    let media_type = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let is_sse = media_type == "text/event-stream";
    let identity = upstream
        .headers()
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .all(|value| value.as_bytes().eq_ignore_ascii_case(b"identity"));
    if is_sse && !identity {
        log(
            route,
            StatusCode::BAD_GATEWAY,
            estimate,
            attempts,
            Some("unsupported_sse_encoding"),
        );
        if let Some(mode) = active_mode {
            return bridge::mode_error(mode, StatusCode::BAD_GATEWAY);
        }
        return failure(
            StatusCode::BAD_GATEWAY,
            "unsupported_sse_encoding",
            0,
            0,
            "bytes",
        );
    }
    if let Some(mode) = active_mode
        && (status != StatusCode::OK || !identity || active_streaming != is_sse)
    {
        let code = if status.is_client_error() || status.is_server_error() {
            status
        } else {
            StatusCode::BAD_GATEWAY
        };
        log(
            route,
            code,
            estimate,
            attempts,
            Some("bridge_upstream_error"),
        );
        return bridge::mode_error(mode, code);
    }
    let translating = active_mode.is_some();
    let mut headers = if translating {
        let mut h = HeaderMap::new();
        h.insert(
            header::CONTENT_TYPE,
            if is_sse {
                "text/event-stream"
            } else {
                "application/json"
            }
            .parse()
            .unwrap(),
        );
        h
    } else {
        end_to_end(upstream.headers())
    };

    let no_body = parts.method == Method::HEAD
        || matches!(status, StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED);
    let expected_bytes = if no_body {
        Some(0)
    } else if is_sse || translating {
        None
    } else {
        upstream.content_length()
    };
    let inspect_json =
        !no_body && identity && (media_type == "application/json" || media_type.ends_with("+json"));
    let report = usage::Report::new(
        route,
        status,
        ticket.map(|ticket| (Arc::clone(&state.tasks), ticket)),
        expected_bytes,
        inspect_json || (translating && !is_sse),
    );
    let original_route = route;
    let route = public_path(route).to_owned();
    let report_error = move |reason| log(&route, status, estimate, attempts, Some(reason));
    let body = if is_sse && !no_body {
        // Invalid SSE terminates the response body after the original status and headers.
        headers.remove(header::CONTENT_LENGTH);
        let sse_mode = if active_mode.is_none()
            && (original_route == "/v1/responses" || original_route.starts_with("/v1/responses/"))
        {
            sse::Mode::Responses
        } else {
            sse::Mode::Default
        };
        let events = sse::validated(upstream.bytes_stream(), sse_mode, report_error);
        match active_mode {
            Some(bridge::Mode::MessagesToChat) => response_stream(bridge::stream(events), report),
            Some(bridge::Mode::ChatToMessages) => {
                response_stream(bridge::chat_stream(events, active_include_usage), report)
            }
            Some(bridge::Mode::ResponsesToMessages) => {
                response_stream(bridge::responses_stream(events), report)
            }
            None => response_stream(events, report),
        }
    } else if let Some(mode) = active_mode {
        let translated = match mode {
            bridge::Mode::MessagesToChat => bridge::json_body(upstream).await,
            bridge::Mode::ChatToMessages => bridge::chat_json_body(upstream).await,
            bridge::Mode::ResponsesToMessages => bridge::responses_json_body(upstream).await,
        };
        let Some(bytes) = translated else {
            log(
                original_route,
                StatusCode::BAD_GATEWAY,
                estimate,
                attempts,
                Some("invalid_bridge_json"),
            );
            return bridge::mode_error(mode, StatusCode::BAD_GATEWAY);
        };
        response_stream(
            futures_util::stream::iter([Ok::<_, std::io::Error>(usage::Chunk::from(bytes))]),
            report,
        )
    } else {
        response_stream(
            upstream.bytes_stream().map(move |result| {
                if result.is_err() {
                    report_error("upstream_body_error");
                }
                result.map(usage::Chunk::from)
            }),
            report,
        )
    };
    log(original_route, status, estimate, attempts, None);
    for name in ["x-kestrel-task-requests", "x-kestrel-task-input-bytes"] {
        headers.remove(name);
    }
    if let Some(ticket) = ticket {
        headers.insert("x-kestrel-task-requests", ticket.requests.into());
        headers.insert("x-kestrel-task-input-bytes", ticket.input_bytes.into());
    }
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.headers_mut() = headers;
    response
        .headers_mut()
        .insert("x-kestrel-estimate-bytes", estimate.into());
    response
        .headers_mut()
        .insert("x-kestrel-limit-bytes", limit.into());
    response
}

fn response_stream<E>(
    stream: impl Stream<Item = Result<usage::Chunk, E>> + Send + 'static,
    mut report: usage::Report,
) -> Body
where
    E: Into<axum::BoxError> + Send + 'static,
{
    Body::from_stream(async_stream::stream! {
        pin_mut!(stream);
        while let Some(result) = stream.next().await {
            match result {
                Ok(chunk) => {
                    report.observe(&chunk);
                    yield Ok(chunk.bytes);
                }
                Err(err) => {
                    report.failed();
                    // Flush earlier bytes before the body error closes the connection.
                    tokio::task::yield_now().await;
                    yield Err(err);
                    return;
                }
            }
        }
        report.eof();
    })
}
