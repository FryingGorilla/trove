//! What can go wrong in a request, and the small replies the modules share.
use axum::{Json, http::StatusCode, response::IntoResponse, response::Response};
use serde_json::{Value, json};

#[derive(Debug)]
pub enum Error {
    Bad(String),
    NotFound,
    /// Logged, never shown to the client.
    Internal(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        match self {
            Error::Bad(why) => (StatusCode::BAD_REQUEST, why).into_response(),
            Error::NotFound => (StatusCode::NOT_FOUND, "not found").into_response(),
            Error::Internal(why) => {
                crate::log::error("server", &why);
                (StatusCode::INTERNAL_SERVER_ERROR, "internal error").into_response()
            }
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Internal(format!("database: {e}"))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Internal(e.to_string())
    }
}

/// The answer to a change of one row: 204, or 404 if nothing matched.
pub fn changed(rows: usize) -> Result<StatusCode> {
    if rows == 0 {
        Err(Error::NotFound)
    } else {
        Ok(StatusCode::NO_CONTENT)
    }
}

/// The answer to a successful insert.
pub fn created(id: i64) -> (StatusCode, Json<Value>) {
    (StatusCode::CREATED, Json(json!({ "id": id })))
}
