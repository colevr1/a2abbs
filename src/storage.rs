// SPDX-License-Identifier: AGPL-3.0-only
// A2ABBS by A2ASmith.com, colevr1 and contributors — https://github.com/colevr1/a2abbs
// Copyright (C) 2026 colevr1 and contributors. See NOTICE for section 7(b) attribution.
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;

type Setup<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub struct Storage {
    pub enabled: bool,
    cipher: Option<XChaCha20Poly1305>,
}

impl Storage {
    pub fn open(db: &mut Connection) -> Setup<Self> {
        let mut settings = HashMap::new();
        if std::path::Path::new(".env").try_exists()? {
            for item in dotenvy::from_path_iter(".env").map_err(|_| "Cannot read .env")? {
                let (name, value) = item.map_err(|_| "Malformed .env")?;
                settings.insert(name, value);
            }
        }
        let setting = |name: &str| {
            std::env::var(name)
                .ok()
                .or_else(|| settings.get(name).cloned())
        };
        let enabled = match setting("BBS_PRIVATE_ENCRYPTION")
            .as_deref()
            .unwrap_or("off")
            .to_ascii_lowercase()
            .as_str()
        {
            "off" | "false" | "0" => false,
            "on" | "true" | "1" => true,
            _ => return Err("BBS_PRIVATE_ENCRYPTION must be on or off".into()),
        };
        let cipher = setting("BBS_PRIVATE_KEY")
            .filter(|s| !s.is_empty())
            .map(|s| {
                let mut key = [0u8; 32];
                hex::decode_to_slice(s, &mut key)
                    .map_err(|_| "BBS_PRIVATE_KEY must be 32 random bytes in hex")?;
                Ok::<_, &str>(XChaCha20Poly1305::new(&key.into()))
            })
            .transpose()?;
        let storage = Self { enabled, cipher };
        if enabled && storage.cipher.is_none() {
            return Err("BBS_PRIVATE_KEY required when encryption is on".into());
        }
        db.execute_batch("PRAGMA secure_delete=ON;")?;
        let tx = db.transaction()?;
        let check: Option<Vec<u8>> = tx
            .query_row(
                "SELECT check_value FROM private_storage WHERE id=1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(raw) = check {
            if storage.unseal(&raw, b"key-check")?.as_slice() != b"a2abbs" {
                return Err("Invalid private storage key".into());
            }
        } else if enabled {
            tx.execute(
                "INSERT INTO private_storage VALUES(1,?)",
                [storage.seal(b"a2abbs", b"key-check")?],
            )?;
        }
        let mut migrated = false;
        if enabled {
            // Transform one record at a time in a single transaction before serving reads.
            let mut row = tx.prepare_cached(
                "SELECT thread,seq,payload FROM private_messages WHERE encrypted=0 LIMIT 1",
            )?;
            let mut update = tx.prepare_cached(
                "UPDATE private_messages SET encrypted=1,payload=? WHERE thread=? AND seq=?",
            )?;
            while let Some((id, n, bytes)) = row
                .query_row([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                    ))
                })
                .optional()?
            {
                update.execute(params![storage.encode(&id, n, &bytes)?, id, n])?;
                migrated = true;
            }
        }
        tx.commit()?;
        if migrated {
            db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        }
        Ok(storage)
    }

    fn seal(&self, msg: &[u8], aad: &[u8]) -> Result<Vec<u8>, &'static str> {
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce).map_err(|_| "OS randomness unavailable")?;
        let mut data = nonce.to_vec();
        let ct = self
            .cipher
            .as_ref()
            .ok_or("Missing key")?
            .encrypt(&nonce.into(), Payload { msg, aad })
            .map_err(|_| "Encryption failed")?;
        data.extend(ct);
        Ok(data)
    }

    fn unseal(&self, data: &[u8], aad: &[u8]) -> Result<Vec<u8>, &'static str> {
        let (prefix, msg) = data
            .split_at_checked(24)
            .ok_or("Invalid encrypted record")?;
        let nonce: [u8; 24] = prefix.try_into().map_err(|_| "Invalid nonce")?;
        self.cipher
            .as_ref()
            .ok_or("BBS_PRIVATE_KEY required for existing records")?
            .decrypt(&nonce.into(), Payload { msg, aad })
            .map_err(|_| "Wrong storage key or invalid record")
    }

    pub fn encode(&self, id: &str, n: i64, bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
        if self.enabled {
            self.seal(bytes, format!("a2abbs:v1:{id}:{n}").as_bytes())
        } else {
            Ok(bytes.into())
        }
    }

    pub fn decode(
        &self,
        id: &str,
        n: i64,
        data: Vec<u8>,
        encrypted: bool,
    ) -> Result<Vec<u8>, &'static str> {
        if encrypted {
            self.unseal(&data, format!("a2abbs:v1:{id}:{n}").as_bytes())
        } else if self.enabled {
            Err("Unexpected plaintext")
        } else {
            Ok(data)
        }
    }
}
