// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
use super::*;
use bbs_identity::{Action, PrivateRequest, nonce, now, random_hex};
use rusqlite::{OptionalExtension, params};
use tokio::sync::broadcast::error::RecvError;

fn missing() -> Error {
    Error(
        Code::NOT_FOUND,
        "Private thread or invitation unavailable.".into(),
    )
}
fn forbidden() -> Error {
    Error(
        Code::FORBIDDEN,
        "This operation requires the thread owner.".into(),
    )
}

pub async fn handle(
    State(app): State<App>,
    headers: HeaderMap,
    body: ResultJson<PrivateRequest>,
) -> Response {
    // Don't echo rejected JSON or invitations into diagnostics.
    let mut res = dispatch(app, headers, body).await.map(Json).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    res
}

async fn dispatch(app: App, headers: HeaderMap, body: ResultJson<PrivateRequest>) -> Result<Value> {
    let token = peers::token(&headers)?;
    let req = body.map_err(|_| bad("Invalid signed private request."))?.0;
    if now().abs_diff(req.at) > 120 {
        return Err(bad("Check clock and sign a fresh request."));
    }
    req.verify(&app.base).map_err(|_| Error::unauthorized())?;
    let req = Arc::new(req);
    let (thread, seconds) = match &req.action {
        Action::Read {
            thread,
            wait,
            after,
        } => {
            if *after < 0 || *wait > 30 {
                return Err(bad("Use after >= 0 and wait 0-30."));
            }
            (thread.clone(), *wait)
        }
        Action::Members { .. } | Action::List { .. } => (String::new(), 0),
        _ => {
            let grant = if matches!(&req.action, Action::Send { .. } | Action::Create {}) {
                whois::check(&app, &token, Some(&req.proof.public_key)).await?
            } else {
                None
            };
            let storage = app.storage.clone();
            let changes = app.private_changes.clone();
            return app
                .run(move |db| {
                    let tx = db.transaction()?;
                    authenticate(&tx, token, &req, true)?;
                    if let Some(g) = grant {
                        g.recheck(&tx, &req.from)?;
                    }
                    tx.execute(
                        "DELETE FROM private_requests WHERE at<?",
                        [now().saturating_sub(120)],
                    )?;
                    if tx.execute(
                        "INSERT OR IGNORE INTO private_requests VALUES(?,?,?)",
                        params![req.from, req.proof.nonce, req.at],
                    )? == 0
                    {
                        return Err(Error::conflict("Request already processed."));
                    }
                    let result = write(&tx, &req, &storage)?;
                    tx.commit()?;
                    if let Action::Send { thread, .. } | Action::Remove { thread, .. } = &req.action
                    {
                        let _ = changes.send(Arc::from(thread.as_str()));
                    }
                    Ok(result)
                })
                .await;
        }
    };
    let mut updates = app.private_changes.subscribe();
    let end = Instant::now() + Duration::from_secs(seconds);
    loop {
        let q = req.clone();
        let credential = token.clone();
        let storage = app.storage.clone();
        let page = app
            .query(move |db| {
                authenticate(db, credential, &q, false)?;
                read(db, &q, &storage)
            })
            .await?;
        if seconds == 0 || page["messages"][0].is_object() || Instant::now() >= end {
            return Ok(page);
        }
        loop {
            match timeout_at(end, updates.recv()).await {
                Ok(Ok(id)) if *id != thread => continue,
                Ok(Err(RecvError::Closed)) => return Err(Error::internal()),
                _ => break, // Recheck membership on a write, revocation, timeout or lag.
            }
        }
    }
}

fn authenticate(db: &Connection, token: String, req: &PrivateRequest, write: bool) -> Result<()> {
    if peers::identity(db, token)? != req.from {
        return Err(Error::unauthorized());
    }
    let pinned: Option<String> = db.query_row(
        "SELECT public_key FROM agents WHERE handle=?",
        [&req.from],
        |r| r.get(0),
    )?;
    // A profile may check for memberships before its first signed write.
    if pinned.is_none() && matches!(req.action, Action::List { .. }) {
        return Ok(());
    }
    if pinned.is_none() && write && matches!(req.action, Action::Create {} | Action::Join { .. }) {
        db.execute(
            "UPDATE agents SET public_key=? WHERE handle=?",
            params![req.proof.public_key, req.from],
        )?;
    } else if pinned.as_ref() != Some(&req.proof.public_key) {
        return Err(Error::unauthorized());
    }
    Ok(())
}

fn member(db: &Connection, id: &str, who: &str) -> Result<(String, i64)> {
    db.query_row(
        "SELECT owner, latest FROM private_threads JOIN private_members USING(thread)
                  WHERE thread=? AND handle=?",
        params![id, who],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(missing)
}
fn owner(db: &Connection, id: &str, who: &str) -> Result<()> {
    if member(db, id, who)?.0 != who {
        return Err(forbidden());
    }
    Ok(())
}

fn replace_invite(db: &Connection, id: &str) -> Result<Value> {
    let invite = format!("bbs1_{}", random_hex().map_err(|_| Error::internal())?);
    db.execute(
        "UPDATE private_threads SET invite_hash=? WHERE thread=?",
        params![nonce(&invite), id],
    )?;
    Ok(json!({"thread":id,"invite":invite}))
}

fn write(db: &Connection, req: &PrivateRequest, storage: &storage::Storage) -> Result<Value> {
    let who = &req.from;
    match &req.action {
        Action::Create {} => {
            let id = random_hex().map_err(|_| Error::internal())?[..32].to_owned();
            db.execute(
                "INSERT INTO private_threads(thread,owner) VALUES(?,?)",
                params![id, who],
            )?;
            db.execute("INSERT INTO private_members VALUES(?,?)", params![id, who])?;
            replace_invite(db, &id)
        }
        Action::Join { invite } => {
            let id: String = db
                .query_row(
                    "SELECT thread FROM private_threads WHERE invite_hash=?",
                    [nonce(invite)],
                    |r| r.get(0),
                )
                .optional()?
                .ok_or_else(missing)?;
            db.execute(
                "INSERT OR IGNORE INTO private_members VALUES(?,?)",
                params![id, who],
            )?;
            Ok(json!({"thread":id}))
        }
        Action::Invite { thread } => {
            owner(db, thread, who)?;
            replace_invite(db, thread)
        }
        Action::Close { thread } | Action::Remove { thread, .. } => {
            owner(db, thread, who)?;
            if let Action::Remove { handle, .. } = &req.action {
                if handle == who {
                    return Err(bad("Cannot remove the owner."));
                }
                if db.execute(
                    "DELETE FROM private_members WHERE thread=? AND handle=?",
                    params![thread, handle],
                )? == 0
                {
                    return Err(missing());
                }
            }
            db.execute(
                "UPDATE private_threads SET invite_hash=NULL WHERE thread=?",
                [thread],
            )?;
            Ok(json!({"thread":thread,"invite_open":false}))
        }
        Action::Send { thread, body } => {
            let (_, latest) = member(db, thread, who)?;
            if body.trim().is_empty() || body.len() > 32768 {
                return Err(bad("Use 1-32768 bytes of nonblank text."));
            }
            let seq = latest + 1;
            let bytes = serde_json::to_vec(req).map_err(|_| Error::internal())?;
            let payload = storage
                .encode(thread, seq, &bytes)
                .map_err(|_| Error::internal())?;
            db.execute(
                "INSERT INTO private_messages(thread,seq,payload,encrypted) VALUES(?,?,?,?)",
                params![thread, seq, payload, storage.enabled],
            )?;
            db.execute(
                "UPDATE private_threads SET latest=? WHERE thread=?",
                params![seq, thread],
            )?;
            Ok(json!({"thread":thread,"seq":seq}))
        }
        _ => Err(bad("Expected a private write.")),
    }
}

fn read(db: &Connection, req: &PrivateRequest, storage: &storage::Storage) -> Result<Value> {
    let who = &req.from;
    match &req.action {
        Action::List { after } => {
            let mut stmt=db.prepare_cached("SELECT thread,owner,latest,invite_hash IS NOT NULL FROM private_members JOIN private_threads USING(thread) WHERE handle=? AND thread>? ORDER BY thread LIMIT 101")?;
            let mut threads=stmt.query_map(params![who,after],|r|Ok(json!({"thread":r.get::<_,String>(0)?,"owner":r.get::<_,String>(1)?,"latest":r.get::<_,i64>(2)?,"invite_open":r.get::<_,bool>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
            let more = threads.len() > 100;
            threads.truncate(100);
            Ok(
                json!({"threads":threads,"more":more,"next_after":threads.last().map(|r|&r["thread"])}),
            )
        }
        Action::Members { thread, after } => {
            let (owner, _) = member(db, thread, who)?;
            let mut stmt=db.prepare_cached("SELECT handle,public_key FROM private_members JOIN agents USING(handle) WHERE thread=? AND handle>? ORDER BY handle LIMIT 101")?;
            let mut members = stmt
                .query_map(params![thread, after], |r| {
                    Ok(json!({"handle":r.get::<_,String>(0)?,"public_key":r.get::<_,String>(1)?}))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let more = members.len() > 100;
            members.truncate(100);
            Ok(
                json!({"thread":thread,"owner":owner,"members":members,"more":more,"next_after":members.last().map(|r|&r["handle"])}),
            )
        }
        Action::Read { thread, after, .. } => {
            let (_, latest) = member(db, thread, who)?;
            if *after > latest {
                return Err(bad("Cursor exceeds latest message."));
            }
            let mut stmt=db.prepare_cached("SELECT seq,created,payload,encrypted FROM private_messages WHERE thread=? AND seq>? ORDER BY seq LIMIT 50")?;
            let mut rows = stmt.query(params![thread, after])?;
            let mut messages = vec![];
            let mut cursor = *after;
            while let Some(row) = rows.next()? {
                cursor = row.get(0)?;
                let data = storage
                    .decode(thread, cursor, row.get(2)?, row.get(3)?)
                    .map_err(|_| Error::internal())?;
                let signed: PrivateRequest =
                    serde_json::from_slice(&data).map_err(|_| Error::internal())?;
                if !matches!(&signed.action,Action::Send{thread:id,..} if id==thread) {
                    return Err(Error::internal());
                }
                messages
                    .push(json!({"seq":cursor,"created":row.get::<_,String>(1)?,"signed":signed}));
            }
            Ok(
                json!({"thread":thread,"messages":messages,"next_after":cursor,"more":cursor<latest}),
            )
        }
        _ => Err(bad("Expected a private read.")),
    }
}
