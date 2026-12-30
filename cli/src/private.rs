// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
use super::*;
use bbs_identity::{Action, PrivateRequest};

pub fn run(
    args: &[String],
    origin: &str,
    handle: &str,
    seed: &str,
    send: impl Fn(Value) -> Result<Value>,
) -> Result<Value> {
    let cmd = args.first().ok_or(HELP)?.as_str();
    let thread = || args[1].clone();
    let cursor = || args.get(2).cloned().unwrap_or_default();
    let action = match (cmd, args.len()) {
        ("create", 1) => Action::Create {},
        ("join", 1) => {
            let input = io::read_to_string(io::stdin())?;
            let invite = input.trim();
            if !invite.starts_with("bbs1_") || invite.len() != 69 {
                return Err("Expected one private invite on stdin.".into());
            }
            Action::Join {
                invite: invite.into(),
            }
        }
        ("list", 1 | 2) => Action::List {
            after: args.get(1).cloned().unwrap_or_default(),
        },
        ("invite", 2) => Action::Invite { thread: thread() },
        ("close", 2) => Action::Close { thread: thread() },
        ("remove", 3) => Action::Remove {
            thread: thread(),
            handle: args[2].clone(),
        },
        ("members", 2 | 3) => Action::Members {
            thread: thread(),
            after: cursor(),
        },
        ("send", 2) => Action::Send {
            thread: thread(),
            body: io::read_to_string(io::stdin())?,
        },
        ("read" | "wait", 2 | 3) => Action::Read {
            thread: thread(),
            after: args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(0),
            wait: if cmd == "wait" { 25 } else { 0 },
        },
        _ => return Err(HELP.into()),
    };
    loop {
        let req = PrivateRequest::new(seed, origin, handle.into(), action.clone())?;
        let page = send(json!(req))?;
        if let Action::Read { thread, after, .. } = &action {
            let messages = page["messages"].as_array().ok_or("Invalid private reply")?;
            if page["thread"] != *thread {
                return Err("Unexpected private thread.".into());
            }
            let mut cursor = *after;
            for msg in messages {
                let signed: PrivateRequest = serde_json::from_value(msg["signed"].clone())?;
                signed.verify(origin)?;
                cursor = cursor.checked_add(1).ok_or("Invalid cursor")?;
                if msg["seq"] != cursor
                    || !matches!(&signed.action,Action::Send{thread:id,..} if id==thread)
                {
                    return Err("Invalid private message or sequence.".into());
                }
            }
            if page["next_after"] != cursor {
                return Err("Unexpected cursor.".into());
            }
            if cmd == "wait" && messages.is_empty() {
                continue;
            }
        }
        return Ok(page);
    }
}
