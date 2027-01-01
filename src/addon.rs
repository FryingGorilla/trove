//! A small add-on for LibreWolf, or another Firefox that takes unsigned ones, made
//! for this Trove when you ask for it. While you are signed in to Stuudium in that
//! browser, it keeps Trove signed in too. Its token opens nothing else.
use axum::Router;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, header};
use axum::response::IntoResponse;
use axum::routing::get;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{Error, Result};
use crate::store::Db;
use crate::{auth, school, web};

/// All that its token opens.
pub const DOOR: &str = "/api/school/stuudium";

const MANIFEST: &str = include_str!("addon/manifest.json");
const SCRIPT: &str = include_str!("addon/background.js");

#[derive(Deserialize)]
struct Asked {
    /// The address your browser has for this Trove.
    at: String,
}

async fn addon(
    State(db): State<Db>,
    headers: HeaderMap,
    Query(asked): Query<Asked>,
) -> Result<impl IntoResponse> {
    auth::only_browser(&db, &headers)?;
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    // Your sign-in will be sent there, so it is this server or nothing.
    let Some(scheme) = ["https", "http"]
        .into_iter()
        .find(|s| !host.is_empty() && asked.at == format!("{s}://{host}"))
    else {
        return Err(Error::Bad("open this from Trove's own page".into()));
    };
    let stuudium = school::host(&db.lock());
    let token = auth::limited_token(&db, "Stuudium add-on", DOOR)?;

    let mut manifest: Value =
        serde_json::from_str(MANIFEST).map_err(|e| Error::Internal(e.to_string()))?;
    // A permission names no port.
    let name = host.trim_end_matches(|c: char| c.is_ascii_digit());
    let name = name.strip_suffix(':').unwrap_or(host);
    if let Some(may) = manifest["permissions"].as_array_mut() {
        may.push(json!(format!("https://{stuudium}/*")));
        may.push(json!(format!("{scheme}://{name}/*")));
    }
    let icon = web::Files::get("icon-192.png").ok_or(Error::NotFound)?;
    let about = json!({ "at": asked.at, "token": token, "stuudium": stuudium });
    let file = zip(&[
        ("manifest.json", manifest.to_string().as_bytes()),
        ("trove.js", format!("const TROVE = {about};\n").as_bytes()),
        ("background.js", SCRIPT.as_bytes()),
        ("icon.png", &icon.data),
    ]);
    Ok(([(header::CONTENT_TYPE, "application/x-xpinstall")], file))
}

/// A zip file, not compressed.
fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut out, mut list) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let start = out.len() as u32;
        let size = (data.len() as u32).to_le_bytes();
        // What is said of a file both before it and in the list at the end:
        // version 2.0, no flags, stored, midnight on the first day zip knows.
        let mut about = vec![20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        about.extend(crc32(data).to_le_bytes());
        about.extend(size);
        about.extend(size);
        about.extend((name.len() as u16).to_le_bytes());
        about.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&about);
        out.extend(name.as_bytes());
        out.extend(*data);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&about);
        list.extend([0; 10]);
        list.extend(start.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let count = (files.len() as u16).to_le_bytes();
    let start = (out.len() as u32).to_le_bytes();
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend(count);
    out.extend(count);
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(start);
    out.extend([0, 0]);
    out
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |c, _| {
            (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())
        })
    })
}

pub fn routes() -> Router<Db> {
    Router::new().route("/api/school/addon.xpi", get(addon))
}

#[cfg(test)]
mod tests {
    #[test]
    fn checksum() {
        // The value every description of CRC-32 gives for these digits.
        assert_eq!(super::crc32(b"123456789"), 0xCBF4_3926);
    }
}
