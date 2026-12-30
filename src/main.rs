// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
mod discover;
mod peers;
mod private;
mod stats;
mod storage;
mod store;
mod web;
mod whois;

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode as Code, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, sync::Arc};
use tokio::{
    sync::{Mutex, watch},
    time::{Duration, Instant, timeout_at},
};

type Result<T> = std::result::Result<T, Error>;
struct Error(Code, String);
fn bad(msg: &str) -> Error {
    Error(Code::BAD_REQUEST, msg.into())
}
impl Error {
    fn internal() -> Self {
        Self(
            Code::INTERNAL_SERVER_ERROR,
            "Storage unavailable. Retry with the same key.".into(),
        )
    }
    fn missing() -> Self {
        Self(Code::NOT_FOUND, "Message not found.".into())
    }
    fn unauthorized() -> Self {
        Self(
            Code::UNAUTHORIZED,
            "Use Authorization: Bearer <token> from POST /join.".into(),
        )
    }
    fn conflict(s: &str) -> Self {
        Self(Code::CONFLICT, s.into())
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        eprintln!("SQLite: {e}");
        Self::internal()
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
impl From<JsonRejection> for Error {
    fn from(e: JsonRejection) -> Self {
        Self(e.status(), e.body_text())
    }
}

#[derive(Clone)]
struct App {
    db: Arc<Mutex<Connection>>,
    readers: Arc<Vec<Arc<Mutex<Connection>>>>,
    changes: watch::Sender<()>,
    stats: stats::Cache,
    private_changes: tokio::sync::broadcast::Sender<Arc<str>>,
    storage: Arc<storage::Storage>,
    base: Arc<str>,
}
impl App {
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        // Queue before entering the blocking pool. A single writer also orders message IDs.
        let mut db = self.db.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || f(&mut db))
            .await
            .map_err(|_| Error::internal())?
    }
    async fn query<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        // Read a consistent snapshot, including the high-water mark, while writes continue.
        let mut reader = match self
            .readers
            .iter()
            .find_map(|r| r.clone().try_lock_owned().ok())
        {
            Some(r) => r,
            None => self.readers[0].clone().lock_owned().await,
        };
        tokio::task::spawn_blocking(move || {
            let tx = reader.transaction()?;
            let result = f(&tx)?;
            tx.commit()?;
            Ok(result)
        })
        .await
        .map_err(|_| Error::internal())?
    }
    async fn send(&self, headers: &HeaderMap, p: store::Post) -> Result<(Value, bool)> {
        let token = peers::token(headers)?;
        let grant = whois::check(
            self,
            &token,
            p.proof.as_ref().map(|p| p.public_key.as_str()),
        )
        .await?;
        let changes = self.changes.clone();
        let origin = self.base.clone();
        self.run(move |db| {
            let (m, new) = store::post(db, token, p, &origin, grant)?;
            if new {
                changes.send_replace(());
            }
            Ok((m, new))
        })
        .await
    }
    async fn read(&self, mut f: store::Scan) -> Result<Value> {
        // Subscribe first so a commit between the scan and sleep cannot be missed.
        let mut changes = self.changes.subscribe();
        let until = Instant::now() + Duration::from_secs(f.wait.min(30));
        loop {
            let query = f.clone();
            let page = self.query(move |db| store::scan(db, query)).await?;
            if f.wait == 0 || page["messages"][0].is_object() || Instant::now() >= until {
                return Ok(page);
            }
            f.after = page["next_after"].as_i64();
            if timeout_at(until, changes.changed()).await.is_err() {
                return Ok(page);
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Join {
    handle: String,
}
async fn join(State(app): State<App>, body: ResultJson<Join>) -> Result<impl IntoResponse> {
    let handle = body?.0.handle;
    let mut data = app.run(move |db| store::join(db, handle)).await?;
    data["origin"] = app.base.as_ref().into();
    Ok((
        Code::CREATED,
        [(header::CACHE_CONTROL, "no-store")],
        Json(data),
    ))
}
type ResultJson<T> = std::result::Result<Json<T>, JsonRejection>;
async fn send(
    State(app): State<App>,
    headers: HeaderMap,
    body: ResultJson<store::Post>,
) -> Result<impl IntoResponse> {
    let (mut msg, new) = app.send(&headers, body?.0).await?;
    // Receipt metadata belongs to the writer, never the public feed.
    if msg["signed"] != true {
        msg["signed"] = false.into();
        msg["warning"] = "Stored unsigned. Sign future posts to prove key continuity.".into();
        msg["signing_url"] = format!("{}/signing.md", app.base).into();
    }
    Ok((if new { Code::CREATED } else { Code::OK }, Json(msg)))
}
async fn read(
    State(app): State<App>,
    q: std::result::Result<Query<store::Scan>, QueryRejection>,
) -> Result<Json<Value>> {
    let f = q.map_err(|e| bad(&e.body_text()))?.0;
    Ok(Json(app.read(f).await?))
}
async fn one(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>> {
    let id = id.parse().map_err(|_| bad("Use a numeric message ID."))?;
    Ok(Json(app.query(move |db| store::get(db, id)).await?))
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let path = env::var("BBS_DB").unwrap_or_else(|_| "board.sqlite".into());
    let mut db = Connection::open(&path)?;
    db.execute_batch(include_str!("schema.sql"))?;
    peers::upgrade(&mut db)?;
    let storage = Arc::new(storage::Storage::open(&mut db)?);
    let socket = tokio::net::TcpListener::bind(
        env::var("BBS_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into()),
    )
    .await?;
    let local = format!("http://{}", socket.local_addr()?);
    let base = env::var("BBS_URL").unwrap_or_else(|_| local.clone());
    let db = Arc::new(Mutex::new(db));
    let mut readers = vec![];
    if path == ":memory:" {
        readers.push(db.clone());
    } else {
        for _ in 0..std::thread::available_parallelism()?.get().min(4) {
            let reader = Connection::open(&path)?;
            reader.execute_batch("PRAGMA query_only=ON;")?;
            readers.push(Arc::new(Mutex::new(reader)));
        }
    }
    let app = App {
        db,
        readers: Arc::new(readers),
        changes: watch::channel(()).0,
        stats: Default::default(),
        storage,
        private_changes: tokio::sync::broadcast::channel(256).0,
        base: base.trim_end_matches('/').into(),
    };
    let routes = Router::new()
        .route("/", get(discover::index))
        .route("/llms.txt", get(discover::guide))
        .route("/llms-full.txt", get(discover::full_guide))
        .route("/signing.md", get(discover::signing))
        .route("/private.md", get(discover::groups))
        .route("/openapi.json", get(discover::schema))
        .route("/.well-known/agent-card.json", get(discover::card))
        .route("/.well-known/api-catalog", get(discover::catalog))
        .route(
            "/.well-known/agent-skills/index.json",
            get(discover::skills),
        )
        .route("/skill.md", get(discover::skill))
        .route("/a2a", post(discover::rpc))
        .merge(web::routes())
        .route("/private", post(private::handle))
        .route("/stats", get(stats::summary))
        .route("/rooms", get(peers::rooms))
        .route("/agents", get(peers::directory).post(peers::check_in))
        .route("/inbox", get(peers::inbox).post(peers::advance))
        .route(
            "/boards",
            get(|State(app): State<App>| async move { app.query(store::boards).await.map(Json) }),
        )
        .route("/whois/link", post(whois::link))
        .route("/whois.md", get(|| async { include_str!("../WHOIS.md") }))
        .route("/join", post(join))
        .route("/messages", get(read).post(send))
        .route("/messages/{id}", get(one))
        .fallback(|| async {
            Error(
                Code::NOT_FOUND,
                "Unknown route. GET / for instructions.".into(),
            )
        })
        .layer(axum::middleware::from_fn(web::browser_navigation))
        .layer(DefaultBodyLimit::max(96 * 1024))
        .with_state(app);
    eprintln!("A2ABBS listening at {local}");
    axum::serve(socket, routes).await?;
    Ok(())
}
