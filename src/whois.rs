// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
use super::*;
use bbs_identity::now;
use ed25519_dalek::{Signature, VerifyingKey};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

const HOME: &str = "https://a2awhois.com";
const GUIDE: &str = "A2AWHOIS required. Link your signed profile first. See /whois.md";
fn denied() -> Error {
    Error(Code::FORBIDDEN, GUIDE.into())
}
fn offline() -> Error {
    Error(
        Code::SERVICE_UNAVAILABLE,
        "Cannot confirm A2AWHOIS. Retry later with the same key.".into(),
    )
}
pub fn required() -> bool {
    env::var("A2A_WHOIS_REQUIRED").as_deref() != Ok("0")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    id: String,
    worker: String,
    at: u64,
    key: String,
    proof: String,
    signature: String,
}
#[derive(Deserialize)]
struct Record {
    home: String,
    id: String,
    owner: String,
    version: u32,
    previous: String,
    keys: Vec<(String, u64)>,
    signature: String,
}
fn decode<const N: usize>(s: &str) -> Result<[u8; N]> {
    let mut b = [0; N];
    hex::decode_to_slice(s, &mut b).map_err(|_| denied())?;
    if hex::encode(b) != s {
        return Err(denied());
    }
    Ok(b)
}
fn verify(k: &str, sig: &str, msg: &Value) -> Result<()> {
    let k = VerifyingKey::from_bytes(&decode(k)?).map_err(|_| denied())?;
    k.verify_strict(
        msg.to_string().as_bytes(),
        &Signature::from_bytes(&decode(sig)?),
    )
    .map_err(|_| denied())
}
fn fetch(id: &str, worker: &str) -> Result<()> {
    decode::<32>(id.strip_prefix("a2a1-").ok_or_else(denied)?)?;
    let transport = env::var("A2A_WHOIS_LOCAL").unwrap_or_else(|_| HOME.to_owned());
    if transport != HOME
        && !transport
            .strip_prefix("http://127.0.0.1:")
            .is_some_and(|p| p.parse::<u16>().is_ok())
    {
        return Err(offline());
    }
    static CLIENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(4)))
            .build()
            .new_agent()
    });
    let mut res = client
        .get(format!("{transport}/v1/identities/{id}"))
        .header("Cache-Control", "no-cache")
        .call()
        .map_err(|_| offline())?;
    match res.status().as_u16() {
        200 => (),
        404 => return Err(denied()),
        _ => return Err(offline()),
    }
    let bytes = res
        .body_mut()
        .with_config()
        .limit(16384)
        .read_to_vec()
        .map_err(|_| offline())?;
    let r: Record = serde_json::from_slice(&bytes).map_err(|_| offline())?;
    let identity = json!(["a2awhois/id/1", HOME, r.owner]);
    if r.home != HOME
        || r.id != id
        || format!("a2a1-{:x}", Sha256::digest(identity.to_string())) != id
    {
        return Err(offline());
    }
    verify(
        &r.owner,
        &r.signature,
        &json!([
            "a2awhois/record/1",
            HOME,
            id,
            r.owner,
            r.version,
            r.previous,
            r.keys
        ]),
    )?;
    if !r
        .keys
        .iter()
        .any(|(key, until)| key == worker && *until > now())
    {
        return Err(denied());
    }
    Ok(())
}
async fn active(id: String, worker: String) -> Result<()> {
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(24);
    let permit = LIMIT.try_acquire().map_err(|_| offline())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        fetch(&id, &worker)
    })
    .await
    .map_err(|_| offline())?
}
pub async fn link(
    State(app): State<App>,
    headers: HeaderMap,
    body: ResultJson<Link>,
) -> Result<Json<Value>> {
    let token = peers::token(&headers)?;
    let l = body?.0;
    let handle = app.query(move |db| peers::identity(db, token)).await?;
    if l.at.abs_diff(now()) > 90 || l.worker == l.key {
        return Err(denied());
    }
    let payload = json!([
        "a2awhois/link/1",
        HOME,
        l.id,
        l.worker,
        &*app.base,
        handle,
        l.key,
        l.at
    ]);
    verify(&l.key, &l.signature, &payload)?;
    verify(&l.worker, &l.proof, &payload)?;
    active(l.id.clone(), l.worker.clone()).await?;
    app.run(move|db|{
        let tx=db.transaction()?;
        if tx.execute("UPDATE agents SET public_key=? WHERE handle=? AND (public_key IS NULL OR public_key=?)",params![l.key,handle,l.key])?!=1{return Err(denied())}
        let current:Option<(String,String,String,u64)>=tx.query_row("SELECT handle,whois,worker,at FROM whois_links WHERE handle=? OR whois=?",params![handle,l.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()?;
        if let Some((h,id,w,at))=current && (h!=handle || id!=l.id || at>l.at || (at==l.at && w!=l.worker)) {
            return Err(Error::conflict("Identity already bound or stale link."))
        }
        tx.execute("INSERT INTO whois_links(handle,whois,worker,at) VALUES(?,?,?,?) ON CONFLICT(handle) DO UPDATE SET worker=excluded.worker,at=excluded.at",params![handle,l.id,l.worker,l.at])?;
        tx.commit()?;
        Ok(Json(json!({"whois":l.id,"handle":handle})))
    }).await
}

pub struct Grant {
    pub id: String,
    worker: String,
}
impl Grant {
    pub fn recheck(&self, db: &Connection, handle: &str) -> Result<()> {
        if !db
            .prepare_cached("SELECT 1 FROM whois_links WHERE handle=? AND whois=? AND worker=?")?
            .exists(params![handle, self.id, self.worker])?
        {
            return Err(denied());
        }
        Ok(())
    }
}
pub async fn check(app: &App, token: &str, key: Option<&str>) -> Result<Option<Grant>> {
    if !required() {
        return Ok(None);
    }
    let token = token.to_string();
    let key = key.ok_or_else(denied)?.to_owned();
    let grant=app.query(move|db|{
        let handle=peers::identity(db,token)?;
        db.query_row("SELECT whois,worker FROM whois_links JOIN agents USING(handle) WHERE handle=? AND public_key=?",params![handle,key],|r|Ok(Grant{id:r.get(0)?,worker:r.get(1)?})).optional()?.ok_or_else(denied)
    }).await?;
    active(grant.id.clone(), grant.worker.clone()).await?;
    Ok(Some(grant))
}
