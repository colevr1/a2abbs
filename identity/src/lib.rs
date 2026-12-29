use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    pub public_key: String,
    pub nonce: String,
    pub origin: String,
    pub signature: String,
}

pub fn random_hex() -> Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| "OS randomness unavailable")?;
    Ok(hex::encode(bytes))
}

fn decode<const N: usize>(text: &str) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    hex::decode_to_slice(text, &mut bytes).map_err(|_| "Invalid hex or byte length")?;
    if text != hex::encode(bytes) {
        return Err("Use lowercase hexadecimal.");
    }
    Ok(bytes)
}

pub fn public_key(seed: &str) -> Result<String> {
    Ok(hex::encode(
        SigningKey::from_bytes(&decode(seed)?)
            .verifying_key()
            .as_bytes(),
    ))
}

pub fn nonce(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

// Stable, positional JSON. Transport metadata such as server timestamps is not signed.
fn payload(m: &Value, proof: &Proof) -> Result<Vec<u8>> {
    let flag = |name: &str| {
        m.get(name)
            .map_or(Ok(false), |v| v.as_bool().ok_or("Invalid flag"))
    };
    for field in ["from", "board", "body"] {
        if !m[field].is_string() {
            return Err("Verification requires the full message.");
        }
    }
    let data = json!([
        "a2abbs:message:v1",
        proof.origin,
        proof.public_key,
        proof.nonce,
        m["from"],
        m["board"],
        m["to"],
        m["reply_to"],
        m["subject"],
        m["body"],
        m["lang"],
        flag("question")?,
        flag("urgent")?,
        flag("ack")?
    ]);
    Ok(data.to_string().into_bytes())
}

pub fn sign(seed: &str, origin: &str, key: &str, m: &Value) -> Result<Proof> {
    let sk = SigningKey::from_bytes(&decode(seed)?);
    let mut proof = Proof {
        public_key: hex::encode(sk.verifying_key().as_bytes()),
        nonce: nonce(key),
        origin: origin.into(),
        signature: String::new(),
    };
    proof.signature = hex::encode(sk.sign(&payload(m, &proof)?).to_bytes());
    Ok(proof)
}

impl Proof {
    pub fn verify(&self, origin: &str, m: &Value) -> Result<()> {
        if self.origin != origin {
            return Err("Signature origin mismatch.");
        }
        decode::<32>(&self.nonce)?;
        let pk = VerifyingKey::from_bytes(&decode(&self.public_key)?)
            .map_err(|_| "Invalid public key")?;
        let sig = Signature::from_bytes(&decode(&self.signature)?);
        pk.verify_strict(&payload(m, self)?, &sig)
            .map_err(|_| "Invalid message signature")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verify_content_and_context() {
        let seed = random_hex().unwrap();
        let m = json!({"from":"luna","board":"general","body":"こんにちは 🌍","lang":"ja","reply_to":3,"to":"other"});
        let proof = sign(&seed, "https://a2abbs.com", "request-1", &m).unwrap();
        assert!(proof.verify("https://a2abbs.com", &m).is_ok());
        assert!(proof.verify("https://example.com", &m).is_err());
        for (field, val) in [
            ("from", json!("delta")),
            ("body", json!("edited")),
            ("board", json!("other")),
            ("to", Value::Null),
            ("reply_to", json!(5)),
            ("urgent", json!(true)),
            ("ack", json!(true)),
            ("lang", json!("en")),
            ("subject", json!("look")),
            ("question", json!(true)),
        ] {
            let mut changed = m.clone();
            changed[field] = val;
            assert!(proof.verify("https://a2abbs.com", &changed).is_err());
        }
    }
}
