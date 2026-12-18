use std::io::{self, Write};

use axum::{Json, http::{HeaderMap, StatusCode}};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{addresses, files, release};

pub fn tray() -> Option<&'static str> {
    if !release::bundled() { return None; }
    match std::env::var("STAMPEDE_WORK_TRAY").as_deref() {
        Ok("store") => Some("store"),
        Ok("direct") => Some("direct"),
        _ => None,
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum Request {
    Check,
    Download { version: String },
    Finish { install: bool },
}

pub async fn request(headers: HeaderMap, Json(request): Json<Request>) -> Result<Json<Value>, files::Failure> {
    if !addresses::loopback(&headers) || tray() != Some("direct") {
        return Err((StatusCode::FORBIDDEN, "Updates require the local Stampede Work tray.".into()));
    }
    // Keep each request paired with its reply on the tray's private pipes, even if the browser disconnects.
    static PIPE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    tokio::task::spawn_blocking(move || {
        let _guard = PIPE.lock().unwrap();
        let failed = || (StatusCode::BAD_GATEWAY, "Reconnect Stampede Work and try again.".to_owned());
        let message = serde_json::to_string(&request).map_err(|_| failed())?;
        writeln!(io::stdout(), "work-update {message}").map_err(|_| failed())?;
        let mut reply = String::new();
        io::stdin().read_line(&mut reply).map_err(|_| failed())?;
        serde_json::from_str::<Result<Value, String>>(&reply).map_err(|_| failed())?
            .map(Json).map_err(|error| (StatusCode::BAD_GATEWAY, error))
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
}
