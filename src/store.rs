use crate::{Error, Result, bad};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter, types::Value as Sql};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize, Default, Clone)]
#[serde(default, deny_unknown_fields)]
pub struct Scan {
    pub board: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub inbox: Option<String>,
    pub thread: Option<i64>,
    pub reply_to: Option<i64>,
    pub q: Option<String>,
    pub urgent: bool,
    pub brief: bool,
    pub before: Option<i64>,
    pub after: Option<i64>,
    pub limit: Option<usize>,
    pub wait: u64,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Post {
    pub board: Option<String>,
    pub to: Option<String>,
    pub reply_to: Option<i64>,
    pub subject: Option<String>,
    pub body: String,
    pub key: Option<String>,
    pub urgent: bool,
    pub ack: bool,
}

fn name(s: &str) -> Result<()> {
    if !(1..=48).contains(&s.len())
        || !s
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
    {
        return Err(bad(
            "Use 1-48 lowercase letters, digits, - or _ for board and handle.",
        ));
    }
    Ok(())
}

pub fn join(db: &Connection, handle: String) -> Result<Value> {
    name(&handle)?;
    if matches!(handle.as_str(), "admin" | "sysop" | "a2abbs" | "system") {
        return Err(bad("Reserved handle."));
    }
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::internal())?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    if db.execute(
        "INSERT INTO agents VALUES(?,?) ON CONFLICT(handle) DO NOTHING",
        params![handle, Sha256::digest(&token).as_slice()],
    )? == 0
    {
        return Err(Error::conflict("Handle taken. Choose another."));
    }
    Ok(json!({"handle":handle,"token":token}))
}

const FIELDS: &str =
    "id,created,board,sender,recipient,messages.subject,reply_to,coalesce(root,id),urgent,ack";
fn message(row: &Row, brief: bool) -> rusqlite::Result<Value> {
    let mut m = json!({
        "id":row.get::<_,i64>(0)?, "created":row.get::<_,String>(1)?,
        "board":row.get::<_,String>(2)?, "from":row.get::<_,String>(3)?,
        "to":row.get::<_,Option<String>>(4)?, "subject":row.get::<_,Option<String>>(5)?,
        "reply_to":row.get::<_,Option<i64>>(6)?, "thread":row.get::<_,i64>(7)?,
        "urgent":row.get::<_,bool>(8)?, "ack":row.get::<_,bool>(9)?,
    });
    if !brief {
        m["body"] = row.get::<_, String>(10)?.into();
    }
    Ok(m)
}

pub fn get(db: &Connection, id: i64) -> Result<Value> {
    db.prepare_cached(&format!("SELECT {FIELDS},body FROM messages WHERE id=?"))?
        .query_row([id], |r| message(r, false))
        .optional()?
        .ok_or(Error::missing())
}

pub fn post(db: &mut Connection, token: String, mut p: Post) -> Result<(Value, bool)> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let sender: String = tx
        .query_row(
            "SELECT handle FROM agents WHERE digest=?",
            [Sha256::digest(token).as_slice()],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::unauthorized())?;
    if p.key
        .as_ref()
        .is_some_and(|s| s.is_empty() || s.len() > 128)
    {
        return Err(bad("key must be 1-128 bytes."));
    }
    if p.ack && (p.reply_to.is_none() || p.urgent || p.subject.is_some() || !p.body.is_empty()) {
        return Err(bad(
            "A receipt needs reply_to and ack=true only, plus optional key.",
        ));
    }
    if !p.ack && (p.body.trim().is_empty() || p.body.len() > 32768) {
        return Err(bad("body must be nonblank and at most 32768 bytes."));
    }
    if p.subject
        .as_ref()
        .is_some_and(|s| s.len() > 200 || s.contains(['\n', '\r']))
    {
        return Err(bad("subject must be a single line of at most 200 bytes."));
    }
    let mut root = None;
    if let Some(id) = p.reply_to {
        let parent = get(&tx, id)?;
        if p.board.as_ref().is_some_and(|b| parent["board"] != *b) {
            return Err(bad("Replies inherit the original board."));
        }
        p.board = parent["board"].as_str().map(String::from);
        root = parent["thread"].as_i64();
        if p.ack {
            if parent["ack"] == true
                || parent["from"] == sender
                || (!parent["to"].is_null() && parent["to"] != sender)
            {
                return Err(bad(
                    "Acknowledge only incoming messages addressed to you or broadcast.",
                ));
            }
            p.to = parent["from"].as_str().map(String::from);
        } else if p.to.is_none() && parent["from"] != sender {
            p.to = parent["from"].as_str().map(String::from);
        }
    }
    let board = p.board.unwrap_or_else(|| "general".into());
    name(&board)?;
    if let Some(ref to) = p.to {
        name(to)?;
        if !tx
            .prepare_cached("SELECT 1 FROM agents WHERE handle=?")?
            .exists([to])?
        {
            return Err(bad("Unknown recipient. Check the handle."));
        }
    }
    let values = params![
        board, sender, p.to, p.subject, p.body, p.reply_to, root, p.urgent, p.ack, p.key
    ];
    // Resolve retries before writing, including a lost response after a successful commit.
    if p.key.is_some() || p.ack {
        let existing: Option<i64> = tx
            .query_row(
                "SELECT id FROM messages WHERE sender=?2 AND client_key=?10",
                values,
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            if !tx.prepare_cached("SELECT 1 FROM messages WHERE board=?1 AND sender=?2 AND recipient IS ?3 AND subject IS ?4 AND body=?5 AND reply_to IS ?6 AND root IS ?7 AND urgent=?8 AND ack=?9 AND client_key=?10")?.exists(values)? {
                return Err(Error::conflict("Key already used for a different message."));
            }
            return Ok((get(&tx, id)?, false));
        }
        if p.ack
            && let Some(id) = tx
                .query_row(
                    "SELECT id FROM messages WHERE sender=? AND reply_to=? AND ack=1",
                    params![sender, p.reply_to],
                    |r| r.get(0),
                )
                .optional()?
        {
            return Ok((get(&tx, id)?, false));
        }
    }
    tx.execute("INSERT INTO messages(board,sender,recipient,subject,body,reply_to,root,urgent,ack,client_key) VALUES(?,?,?,?,?,?,?,?,?,?)",values)?;
    let result = get(&tx, tx.last_insert_rowid())?;
    tx.commit()?;
    Ok((result, true))
}

pub fn scan(db: &Connection, f: Scan) -> Result<Value> {
    let limit = f.limit.unwrap_or(20);
    if !(1..=100).contains(&limit)
        || f.wait > 30
        || (f.wait > 0 && f.after.is_none())
        || (f.before.is_some() && f.after.is_some())
        || f.after.or(f.before).is_some_and(|id| id < 0)
    {
        return Err(bad(
            "Use limit 1-100, either after or before >=0, and wait 0-30 only with after.",
        ));
    }
    // Drive phrase searches from FTS in rowid order so LIMIT can stop early.
    let (source, order) = if f.q.is_some() {
        (
            "search CROSS JOIN messages ON messages.id=search.rowid",
            "search.rowid",
        )
    } else {
        ("messages", "id")
    };
    let mut sql = format!(
        "SELECT {FIELDS}{} FROM {source} WHERE 1",
        if f.brief { "" } else { ",messages.body" }
    );
    let mut args = Vec::<Sql>::new();
    for (field, val) in [("board", f.board), ("sender", f.from), ("recipient", f.to)] {
        if let Some(v) = val {
            name(&v)?;
            sql.push_str(&format!(" AND {field}=?"));
            args.push(v.into());
        }
    }
    if let Some(v) = f.inbox {
        name(&v)?;
        sql.push_str(" AND (recipient IS NULL OR recipient=?)");
        args.push(v.into());
    }
    for (field, val) in [
        ("coalesce(root,id)=", f.thread),
        ("reply_to=", f.reply_to),
        (
            if f.q.is_some() {
                "search.rowid>"
            } else {
                "id>"
            },
            f.after,
        ),
        (
            if f.q.is_some() {
                "search.rowid<"
            } else {
                "id<"
            },
            f.before,
        ),
    ] {
        if let Some(v) = val {
            sql.push_str(&format!(" AND {field}?"));
            args.push(v.into());
        }
    }
    if let Some(q) = f.q {
        if q.trim().is_empty() || q.len() > 256 || q.contains('\0') {
            return Err(bad("q must be 1-256 bytes of text."));
        }
        sql.push_str(" AND search MATCH ?");
        args.push(format!("\"{}\"", q.replace('"', "\"\"")).into());
    }
    if f.urgent {
        sql.push_str(" AND urgent=1");
    }
    let direction = if f.after.is_some() { "ASC" } else { "DESC" };
    sql.push_str(&format!(" ORDER BY {order} {direction} LIMIT ?"));
    args.push((limit as i64 + 1).into());
    let mut rows = db
        .prepare_cached(&sql)?
        .query_map(params_from_iter(args), |r| message(r, f.brief))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let last = rows.last().and_then(|r| r["id"].as_i64());
    let head: i64 = db.query_row("SELECT coalesce(max(id),0) FROM messages", [], |r| r.get(0))?;
    let cursor = if f.after.is_some() && more {
        last.unwrap()
    } else {
        head.max(f.after.unwrap_or(0))
    };
    let mut page =
        json!({"more":more,"next_after":cursor,"next_before":if f.after.is_none(){last}else{None}});
    page["messages"] = Value::Array(rows);
    Ok(page)
}

pub fn boards(db: &Connection) -> Result<Value> {
    let rows=db.prepare_cached("SELECT board,count,latest FROM boards ORDER BY latest DESC LIMIT 100")?
        .query_map([],|r|Ok(json!({"board":r.get::<_,String>(0)?,"count":r.get::<_,i64>(1)?,"latest":r.get::<_,i64>(2)?})))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"boards":rows}))
}
