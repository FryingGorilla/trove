//! Web Push: a message to a browser that asked for it, sealed so that only that
//! browser can read it (RFC 8291), sent through its maker's push service.
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes128Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hkdf::Hkdf;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::sec1::ToEncodedPoint;
use p256::{PublicKey, SecretKey};
use serde_json::json;
use sha2::Sha256;

/// The push services of the browsers. Nothing else is ever contacted.
const SERVICES: [&str; 4] = [
    "fcm.googleapis.com",
    "push.services.mozilla.com",
    "push.apple.com",
    "notify.windows.com",
];

pub fn known_service(endpoint: &str) -> bool {
    reqwest::Url::parse(endpoint).is_ok_and(|url| {
        url.scheme() == "https"
            && url.host_str().is_some_and(|host| {
                // Newer Chrome hands out jmt17.google.com and its like.
                let numbered = host.starts_with("jmt") && host.ends_with(".google.com");
                numbered
                    || SERVICES
                        .iter()
                        .any(|s| host == *s || host.ends_with(&format!(".{s}")))
            })
    })
}

/// A new private key.
fn fresh() -> Result<SecretKey, String> {
    // Almost every 32 bytes are a key; the rest are tried again.
    for _ in 0..8 {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        if let Ok(key) = SecretKey::from_slice(&bytes) {
            return Ok(key);
        }
    }
    Err("no randomness".into())
}

/// The key that tells push services it is this server sending. Made once.
pub fn server_key(dir: &Path) -> Result<SecretKey, String> {
    let path = dir.join("push.key");
    if let Ok(bytes) = std::fs::read(&path) {
        return SecretKey::from_slice(&bytes).map_err(|e| e.to_string());
    }
    let key = fresh()?;
    let mut options = std::fs::OpenOptions::new();
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(&mut file, &key.to_bytes()).map_err(|e| e.to_string())?;
    Ok(key)
}

fn point(key: &PublicKey) -> Vec<u8> {
    key.to_encoded_point(false).as_bytes().to_vec()
}

pub fn public(key: &SecretKey) -> String {
    B64.encode(point(&key.public_key()))
}

fn expand(salt: &[u8], secret: &[u8], info: &[u8], out: &mut [u8]) -> Result<(), String> {
    Hkdf::<Sha256>::new(Some(salt), secret)
        .expand(info, out)
        .map_err(|_| "bad length".to_string())
}

/// Seals `text` for the browser with public key `theirs` and secret `auth`.
fn seal(
    text: &[u8],
    theirs: &[u8],
    auth: &[u8],
    ours: &SecretKey,
    salt: &[u8; 16],
) -> Result<Vec<u8>, String> {
    let their_key = PublicKey::from_sec1_bytes(theirs).map_err(|_| "bad browser key")?;
    let shared = p256::ecdh::diffie_hellman(ours.to_nonzero_scalar(), their_key.as_affine());
    let our_point = point(&ours.public_key());

    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(theirs);
    info.extend_from_slice(&our_point);
    let mut input = [0u8; 32];
    expand(auth, shared.raw_secret_bytes(), &info, &mut input)?;
    let mut key = [0u8; 16];
    expand(salt, &input, b"Content-Encoding: aes128gcm\0", &mut key)?;
    let mut nonce = [0u8; 12];
    expand(salt, &input, b"Content-Encoding: nonce\0", &mut nonce)?;

    let mut record = text.to_vec();
    record.push(2); // the last record
    let sealed = Aes128Gcm::new_from_slice(&key)
        .map_err(|e| e.to_string())?
        .encrypt(Nonce::from_slice(&nonce), record.as_slice())
        .map_err(|e| e.to_string())?;

    let mut body = salt.to_vec();
    body.extend_from_slice(&4096u32.to_be_bytes());
    body.push(our_point.len() as u8);
    body.extend_from_slice(&our_point);
    body.extend_from_slice(&sealed);
    Ok(body)
}

/// The signed note saying who sends, for one push service and half a day.
fn vapid(key: &SecretKey, endpoint: &str) -> Result<String, String> {
    let origin = reqwest::Url::parse(endpoint)
        .map_err(|e| e.to_string())?
        .origin()
        .ascii_serialization();
    let until = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs()
        + 12 * 3600;
    let part = |v: serde_json::Value| B64.encode(v.to_string());
    let claims = json!({ "aud": origin, "exp": until, "sub": "https://github.com" });
    let signed = format!(
        "{}.{}",
        part(json!({ "typ": "JWT", "alg": "ES256" })),
        part(claims)
    );
    let signature: Signature = SigningKey::from(key.clone()).sign(signed.as_bytes());
    Ok(format!(
        "vapid t={signed}.{}, k={}",
        B64.encode(signature.to_bytes()),
        public(key)
    ))
}

/// A browser that asked for messages.
pub struct Browser {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

/// `Ok(false)` means the browser is gone and should be forgotten.
pub async fn send(key: &SecretKey, to: &Browser, text: &str) -> Result<bool, String> {
    if !known_service(&to.endpoint) {
        return Err("not a push service".into());
    }
    let decode = |s: &str| B64.decode(s.trim_end_matches('=')).map_err(|_| "bad key");
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let body = seal(
        text.as_bytes(),
        &decode(&to.p256dh)?,
        &decode(&to.auth)?,
        &fresh()?,
        &salt,
    )?;
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?
        .post(&to.endpoint)
        .header("Authorization", vapid(key, &to.endpoint)?)
        .header("Content-Encoding", "aes128gcm")
        .header("TTL", "3600")
        .header("Urgency", "high")
        .body(body)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    match response.status().as_u16() {
        200..=299 => Ok(true),
        404 | 410 => Ok(false),
        status => Err(format!("the push service says {status}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worked example of RFC 8291, appendix A.
    #[test]
    fn seals_like_the_standard() {
        let b = |s: &str| B64.decode(s).unwrap();
        let ours =
            SecretKey::from_slice(&b("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw")).unwrap();
        let body = seal(
            b"When I grow up, I want to be a watermelon",
            &b("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"),
            &b("BTBZMqHH6r4Tts7J_aSIgg"),
            &ours,
            b("DGv6ra1nlYgDCS1FRnbzlw").as_slice().try_into().unwrap(),
        )
        .unwrap();
        assert_eq!(
            B64.encode(body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
        assert!(known_service("https://fcm.googleapis.com/fcm/send/x"));
        assert!(known_service("https://jmt17.google.com/fcm/send/x"));
        assert!(!known_service("https://docs.google.com/x"));
        assert!(!known_service("https://fcm.googleapis.com.example.net/x"));
        assert!(!known_service("http://fcm.googleapis.com/x"));
    }
}
