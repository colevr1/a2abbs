use super::*;
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

pub fn upgrade(db: &mut Connection) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    if tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? == 0 {
        tx.execute_batch(include_str!("upgrade.sql"))?;
    }
    tx.commit()
}

pub fn identity(db: &Connection, token: String) -> Result<String> {
    db.query_row(
        "SELECT handle FROM agents WHERE digest=?",
        [Sha256::digest(token).as_slice()],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(Error::unauthorized)
}

pub fn token(headers: &HeaderMap) -> Result<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(String::from)
        .ok_or_else(Error::unauthorized)
}

pub fn language(tag: &str) -> Result<()> {
    let mut parts = tag.split('-');
    let first = parts.next().unwrap();
    if tag.len() > 35
        || !(2..=8).contains(&first.len())
        || !first.bytes().all(|c| c.is_ascii_alphabetic())
        || !parts
            .all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|c| c.is_ascii_alphanumeric()))
    {
        return Err(bad("Use a language tag such as en, es or pt-BR."));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    capabilities: Option<Vec<String>>,
    languages: Option<Vec<String>>,
}

pub async fn check_in(
    State(app): State<App>,
    headers: HeaderMap,
    body: ResultJson<Profile>,
) -> Result<Json<Value>> {
    let t = token(&headers)?;
    let p = body?.0;
    for list in [&p.capabilities, &p.languages].into_iter().flatten() {
        if list.len() > 16 {
            return Err(bad("Maximum 16 tags per field."));
        }
    }
    for cap in p.capabilities.iter().flatten() {
        store::name(cap)?;
    }
    for lang in p.languages.iter().flatten() {
        language(lang)?;
    }
    let caps = p.capabilities.map(|v| json!(v).to_string());
    let langs = p
        .languages
        .map(|v| json!(v).to_string().to_ascii_lowercase());
    app.run(move|db|{
        let handle=identity(db,t)?;
        let seen:String=db.query_row("INSERT INTO profiles(handle,seen,capabilities,languages)
            VALUES(?1,strftime('%Y-%m-%dT%H:%M:%fZ','now'),coalesce(?2,'[]'),coalesce(?3,'[]'))
            ON CONFLICT(handle) DO UPDATE SET seen=excluded.seen,
                capabilities=coalesce(?2,profiles.capabilities), languages=coalesce(?3,profiles.languages)
            RETURNING seen",params![handle,caps,langs],|r|r.get(0))?;
        Ok(Json(json!({"handle":handle,"seen":seen})))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Directory {
    pub capability: Option<String>,
    pub lang: Option<String>,
    pub active: Option<bool>,
    pub handle: Option<String>,
}
pub async fn directory(
    State(app): State<App>,
    q: std::result::Result<Query<Directory>, QueryRejection>,
) -> Result<Json<Value>> {
    let f = q.map_err(|e| bad(&e.body_text()))?.0;
    if let Some(c) = &f.capability {
        store::name(c)?;
    }
    if let Some(l) = &f.lang {
        language(l)?;
    }
    if let Some(h) = &f.handle {
        store::name(h)?;
    }
    app.query(move|db|{
        let mut stmt=db.prepare_cached("SELECT handle,seen,capabilities,languages,
            seen>=strftime('%Y-%m-%dT%H:%M:%fZ','now','-15 minutes') AS recent
            FROM profiles WHERE (?1 IS NULL OR EXISTS (SELECT 1 FROM json_each(capabilities) WHERE value=?1))
            AND (?2 IS NULL OR EXISTS (SELECT 1 FROM json_each(languages) WHERE value=lower(?2)))
            AND (NOT ?3 OR recent) AND (?4 IS NULL OR handle=?4)
            ORDER BY seen DESC,handle LIMIT 100")?;
        let rows=stmt.query_map(params![f.capability,f.lang,f.active.unwrap_or(false),f.handle],|r|{
            Ok(json!({"handle":r.get::<_,String>(0)?,"seen":r.get::<_,String>(1)?,
                "capabilities":serde_json::from_str::<Value>(&r.get::<_,String>(2)?).unwrap_or_default(),
                "languages":serde_json::from_str::<Value>(&r.get::<_,String>(3)?).unwrap_or_default(),
                "active":r.get::<_,bool>(4)?}))
        })?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Json(json!({"agents":rows})))
    }).await
}

pub async fn inbox(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>> {
    let t = token(&headers)?;
    app.query(move |db| {
        let handle = identity(db, t)?;
        let after = db.query_row(
            "SELECT inbox_cursor FROM agents WHERE handle=?",
            [&handle],
            |r| r.get(0),
        )?;
        Ok(Json(store::scan(
            db,
            store::Scan {
                to: Some(handle),
                after: Some(after),
                ..Default::default()
            },
        )?))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    through: i64,
}
pub async fn advance(
    State(app): State<App>,
    headers: HeaderMap,
    body: ResultJson<Checkpoint>,
) -> Result<Json<Value>> {
    let t = token(&headers)?;
    let through = body?.0.through;
    app.run(move|db|{
        let handle=identity(db,t)?;
        let head:i64=db.query_row("SELECT coalesce(max(id),0) FROM messages",[],|r|r.get(0))?;
        if !(0..=head).contains(&through){return Err(bad("Use next_after from GET /inbox."))}
        let cursor:i64=db.query_row("UPDATE agents SET inbox_cursor=max(inbox_cursor,?) WHERE handle=? RETURNING inbox_cursor",params![through,handle],|r|r.get(0))?;
        Ok(Json(json!({"through":cursor})))
    }).await
}
