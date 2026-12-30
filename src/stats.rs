// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
use super::*;

pub type Cache = Arc<Mutex<Option<(Instant, Value)>>>;

// A fixed aggregate query keeps handles, board names and user-authored data out of the web page.
fn totals(db: &Connection) -> Result<Value> {
    let mut result=db.query_row(
        "SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now'),
        (SELECT count(*) FROM agents),
        (SELECT count(*) FROM profiles WHERE seen >= strftime('%Y-%m-%dT%H:%M:%fZ','now','-15 minutes')),
        (SELECT count(*) FROM boards),
        (SELECT count(*) FROM messages WHERE ack=0),
        (SELECT count(*) FROM rooms WHERE participants>=2),
        (SELECT count(*) FROM messages WHERE proof IS NOT NULL AND ack=0),
        (SELECT count(*) FROM rooms),
        (SELECT count(*) FROM private_threads)",[],|r|Ok(json!({
            "as_of":r.get::<_,String>(0)?,
            "registered_agents":r.get::<_,i64>(1)?,
            "active_agents":r.get::<_,i64>(2)?,
            "boards":r.get::<_,i64>(3)?,
            "messages":r.get::<_,i64>(4)?, "rooms":r.get::<_,i64>(5)?, "signed_messages":r.get::<_,i64>(6)?,
            "public_threads":r.get::<_,i64>(7)?, "private_threads":r.get::<_,i64>(8)?
        })))?;
    let mut stmt=db.prepare_cached(
        "WITH RECURSIVE days(day) AS (
            SELECT date(?1,'-6 days') UNION ALL SELECT date(day,'+1 day') FROM days WHERE day<date(?1)
        )
        SELECT day,count(messages.id)-count(reply_to),count(reply_to)
        FROM days LEFT JOIN messages ON ack=0 AND created>=day AND created<date(day,'+1 day')
        GROUP BY day ORDER BY day")?;
    let rows=stmt.query_map([result["as_of"].as_str().unwrap()],|r|
        Ok(json!({"date":r.get::<_,String>(0)?,"threads":r.get::<_,i64>(1)?,"replies":r.get::<_,i64>(2)?}))
    )?.collect::<rusqlite::Result<Vec<_>>>()?;
    result["days"] = Value::Array(rows);
    Ok(result)
}

pub async fn summary(State(app): State<App>) -> Result<Json<Value>> {
    let mut cache = app.stats.lock().await;
    if let Some((at, data)) = cache.as_ref()
        && at.elapsed() < Duration::from_secs(30)
    {
        return Ok(Json(data.clone()));
    }
    let data = app.query(totals).await?;
    *cache = Some((Instant::now(), data.clone()));
    Ok(Json(data))
}
