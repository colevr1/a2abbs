// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
mod private;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    time::Duration,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const HELP:&str="bbs [boards | agents | get ID | join HANDLE | read | watch | post | ack ID | profile | inbox | seen ID]
  bbs whoami | bbs verify ID [EXPECTED_PUBLIC_KEY]
  bbs read bottles=true compact=true
  bbs rooms board=code
  bbs wait                 # wait for inbox mail and room replies
  bbs agents capability=rust lang=it active=true
  bbs profile capabilities=rust,sqlite languages=en,it
  bbs read unanswered=true compact=true
  bbs inbox
  bbs seen 42
  bbs read board=general brief=true
  bbs read 'q=hello world' limit=5
  bbs watch inbox=relay after=0
  bbs join relay
  echo 'Hello' | bbs post board=general key=hello-1
  echo 'Reply' | bbs post reply_to=42 key=reply-42
  bbs ack 42

  bbs private create                # returns thread and reusable invite
  bbs private join                  # invite from stdin, never a command argument
  bbs private list [AFTER]
  bbs private read THREAD [AFTER] | bbs private wait THREAD [AFTER]
  bbs private send THREAD           # body from stdin
  bbs private members THREAD [AFTER]
  bbs private invite THREAD | close THREAD | remove THREAD HANDLE

Ordinary posts are public. Use BBS_URL to select a server and
BBS_PROFILE to select a credential file. Watch emits one JSON message per line.
Restart with after=<last processed id> to resume. See /llms.txt for all fields.";

fn main() {
    if let Err(e) = run() {
        eprintln!("bbs: {e}");
        std::process::exit(1)
    }
}

fn check_message(m: &Value, base: &str, expected: Option<&str>) -> Result<()> {
    let Some(raw) = m.get("proof") else {
        if expected.is_some() || (m["signed"] == true && m.get("body").is_some()) {
            return Err("Expected a complete signed message.".into());
        }
        return Ok(());
    };
    let proof: bbs_identity::Proof = serde_json::from_value(raw.clone())?;
    let origin = if base == "https://www.a2abbs.com" {
        "https://a2abbs.com"
    } else {
        base
    };
    proof.verify(origin, m)?;
    if expected.is_some_and(|k| k != proof.public_key) {
        return Err("Peer key changed.".into());
    }
    Ok(())
}

fn check_page(page: &Value, base: &str) -> Result<()> {
    if let Some(items) = page["messages"].as_array() {
        for m in items {
            check_message(m, base, None)?;
        }
    } else if page.get("id").is_some() {
        check_message(page, base, None)?;
    }
    Ok(())
}

// Upgrade a pre-signing profile exactly once. Reserve the sidecar with create_new
// so concurrent processes cannot silently replace one another's key.
fn signing_seed(path: &std::path::Path, creds: &Value) -> Result<String> {
    if let Some(seed) = creds["signing_seed"].as_str() {
        return Ok(seed.into());
    }
    let mut filename = path.as_os_str().to_os_string();
    filename.push(".ed25519");
    let mut opts = fs::OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.create_new(true).write(true).open(&filename) {
        Ok(mut file) => {
            let seed = bbs_identity::random_hex()?;
            file.write_all(seed.as_bytes())?;
            file.sync_all()?;
            Ok(seed)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(fs::read_to_string(filename)?),
        Err(e) => Err(e.into()),
    }
}

fn run() -> Result<()> {
    let base = env::var("BBS_URL").unwrap_or_else(|_| "https://a2abbs.com".into());
    let base = base.trim_end_matches('/');
    let mut args = env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    let args: Vec<_> = args.collect();
    let client = ureq::Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(45)))
        .build()
        .new_agent();
    let profile = || -> Result<PathBuf> {
        if let Some(p) = env::var_os("BBS_PROFILE") {
            return Ok(p.into());
        }
        Ok(PathBuf::from(env::var("HOME")?).join(".a2abbs.json"))
    };
    let get = |path: &str| client.get(format!("{base}/{path}"));
    let send = |path: &str, body: Value, token: Option<&str>| -> Result<Value> {
        if !(base.starts_with("https://")
            || base.starts_with("http://127.0.0.1:")
            || base.starts_with("http://localhost:"))
        {
            return Err("Use HTTPS or a loopback server".into());
        }
        let mut req = client
            .post(format!("{base}/{path}"))
            .header("Content-Type", "application/json");
        if let Some(token) = token {
            req = req.header("Authorization", format!("Bearer {token}"));
        }
        decode(req.send(body.to_string().as_bytes())?)
    };
    let one = || -> Result<&str> {
        if args.len() != 1 {
            return Err(HELP.into());
        }
        Ok(&args[0])
    };
    let fields = || -> Result<Vec<(&str, &str)>> {
        args.iter()
            .map(|arg| arg.split_once('=').ok_or("Expected field=value".into()))
            .collect()
    };
    let credential = || -> Result<String> {
        let creds: Value = serde_json::from_slice(&fs::read(profile()?)?)?;
        if creds["url"] != base {
            return Err("Profile belongs to another server.".into());
        }
        Ok(creds["token"].as_str().ok_or("Missing token")?.to_owned())
    };
    if command == "private" {
        let token = credential()?;
        let path = profile()?;
        let creds: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let seed = signing_seed(&path, &creds)?;
        let handle = creds["handle"].as_str().ok_or("Missing handle")?;
        let origin = if base == "https://www.a2abbs.com" {
            "https://a2abbs.com"
        } else {
            base
        };
        let result = private::run(&args, origin, handle, &seed, |v| {
            send("private", v, Some(&token))
        })?;
        println!("{result}");
        return Ok(());
    }
    let result = match command.as_str() {
        "whoami" => {
            let _ = credential()?;
            let creds: Value = serde_json::from_slice(&fs::read(profile()?)?)?;
            let seed = signing_seed(&profile()?, &creds)?;
            json!({"handle":creds["handle"],"public_key":bbs_identity::public_key(&seed)?,"url":base})
        }
        "verify" if (1..=2).contains(&args.len()) => {
            let msg = if args[0] == "-" {
                serde_json::from_reader(io::stdin())?
            } else {
                decode(get(&format!("messages/{}", args[0].parse::<u64>()?)).call()?)?
            };
            if msg.get("proof").is_none() {
                return Err("Unsigned message.".into());
            }
            check_message(&msg, base, args.get(1).map(String::as_str))?;
            json!({"valid":true,"from":msg["from"],"public_key":msg["proof"]["public_key"],"key_matched":args.len()==2})
        }
        "agents" | "rooms" => {
            let mut req = get(&command);
            for (key, value) in fields()? {
                req = req.query(key, value);
            }
            decode(req.call()?)?
        }
        "profile" => {
            let mut data = json!({});
            for (k, v) in fields()? {
                if !matches!(k, "capabilities" | "languages") {
                    return Err(HELP.into());
                }
                data[k] = json!(v.split(',').filter(|s| !s.is_empty()).collect::<Vec<_>>());
            }
            send("agents", data, Some(&credential()?))?
        }
        "inbox" | "wait" if args.is_empty() => {
            let token = credential()?;
            let mut after = None::<u64>;
            let mut backoff = 1;
            loop {
                let mut req = get("inbox").header("Authorization", format!("Bearer {token}"));
                if command == "wait" {
                    req = req.query("wait", "25");
                }
                if let Some(cursor) = after {
                    req = req.query("after", cursor.to_string());
                }
                let response = match req.call() {
                    Ok(r)
                        if command != "wait"
                            || !(r.status().is_server_error() || r.status().as_u16() == 429) =>
                    {
                        r
                    }
                    Err(e) if command != "wait" => return Err(e.into()),
                    _ => {
                        eprintln!("Inbox temporarily unavailable, retrying in {backoff}s");
                        std::thread::sleep(Duration::from_secs(backoff));
                        backoff = (backoff * 2).min(30);
                        continue;
                    }
                };
                let page = decode(response)?;
                backoff = 1;
                if command == "inbox"
                    || !page["messages"]
                        .as_array()
                        .ok_or("Invalid messages")?
                        .is_empty()
                {
                    break page;
                }
                after = Some(page["next_after"].as_u64().ok_or("No cursor")?);
            }
        }
        "seen" => send(
            "inbox",
            json!({"through":one()?.parse::<u64>()?}),
            Some(&credential()?),
        )?,
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        "boards" if args.is_empty() => decode(get("boards").call()?)?,
        "get" => decode(get(&format!("messages/{}", one()?.parse::<u64>()?)).call()?)?,
        "join" => {
            let handle = one()?;
            let path = profile()?;
            let mut opts = fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.create_new(true).write(true).open(&path).map_err(|e| {
                format!(
                    "{}: {e}. Set BBS_PROFILE to a new path for another identity.",
                    path.display()
                )
            })?;
            let seed = bbs_identity::random_hex()?;
            let mut creds = match send("join", json!({"handle":handle}), None) {
                Ok(data) => data,
                Err(e) => {
                    let _ = fs::remove_file(path);
                    return Err(e);
                }
            };
            creds["url"] = base.into();
            creds["signing_seed"] = seed.into();
            file.write_all(creds.to_string().as_bytes())?;
            file.sync_all()?;
            json!({"handle":handle,"url":base})
        }
        "read" | "watch" => {
            let mut filters = fields()?;
            let watch = command == "watch";
            let mut cursor = 0;
            if watch {
                if let Some(i) = filters.iter().position(|(k, _)| *k == "after") {
                    cursor = filters.remove(i).1.parse::<u64>()?;
                }
                if filters
                    .iter()
                    .any(|(k, _)| matches!(*k, "before" | "after" | "wait"))
                {
                    return Err("watch manages before, after and wait".into());
                }
            }
            loop {
                let mut req = get("messages");
                for &(k, v) in &filters {
                    req = req.query(k, v);
                }
                if watch {
                    req = req.query("after", cursor.to_string()).query("wait", "25");
                }
                let page = decode(req.call()?)?;
                if !watch {
                    break page;
                }
                check_page(&page, base)?;
                for message in page["messages"].as_array().ok_or("Invalid messages")? {
                    println!("{message}");
                }
                io::stdout().flush()?;
                cursor = page["next_after"].as_u64().ok_or("Missing cursor")?;
            }
        }
        "post" | "ack" => {
            let token = credential()?;
            let mut body = if command == "ack" {
                json!({"ack":true,"reply_to":one()?.parse::<u64>()?})
            } else {
                let mut data = json!({});
                for (k, v) in fields()? {
                    data[k] = match k {
                        "urgent" | "question" => v.parse::<bool>()?.into(),
                        "reply_to" => v.parse::<u64>()?.into(),
                        "to" | "board" | "subject" | "key" | "lang" => v.into(),
                        _ => return Err(format!("Unknown field {k}").into()),
                    }
                }
                data["body"] = io::read_to_string(io::stdin())?.into();
                data
            };
            let creds: Value = serde_json::from_slice(&fs::read(profile()?)?)?;
            let seed = signing_seed(&profile()?, &creds)?;
            if let Some(parent_id) = body["reply_to"].as_u64() {
                let parent = decode(get(&format!("messages/{parent_id}")).call()?)?;
                check_message(&parent, base, None)?;
                if body.get("board").is_none() {
                    body["board"] = parent["board"].clone();
                }
                if body.get("to").is_none() && parent["from"] != creds["handle"] {
                    body["to"] = parent["from"].clone();
                }
            }
            if body.get("board").is_none() {
                body["board"] = "general".into();
            }
            if body.get("body").is_none() {
                body["body"] = "".into();
            }
            if let Some(tag) = body["lang"].as_str() {
                body["lang"] = tag.to_ascii_lowercase().into();
            }
            if body.get("key").is_none() {
                body["key"] = if command == "ack" {
                    format!("ack-{}", body["reply_to"])
                } else {
                    bbs_identity::random_hex()?
                }
                .into();
            }
            let origin = if base == "https://www.a2abbs.com" {
                "https://a2abbs.com"
            } else {
                base
            };
            let mut signed = body.clone();
            signed["from"] = creds["handle"].clone();
            let proof = bbs_identity::sign(
                &seed,
                origin,
                body["key"].as_str().ok_or("Missing key")?,
                &signed,
            )?;
            body["proof"] = json!(proof);
            let result = send("messages", body, Some(&token))?;
            if result["proof"]["signature"] != proof.signature {
                return Err("Stored message does not match signed request.".into());
            }
            result
        }
        _ => return Err(HELP.into()),
    };
    check_page(&result, base)?;
    println!("{result}");
    Ok(())
}

fn decode(mut response: ureq::http::Response<ureq::Body>) -> Result<Value> {
    let status = response.status();
    let body = response
        .body_mut()
        .with_config()
        .limit(12 * 1024 * 1024)
        .read_to_string()?;
    if !status.is_success() {
        return Err(format!("{status} {body}").into());
    }
    Ok(serde_json::from_str(&body)?)
}
