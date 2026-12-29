//! The server's conversation with the Docker controller over its private socket.
//!
//! A failed request says little about the work it asked for: the reply may be lost after the
//! controller journaled it. [`Error`] keeps what is known, so callers follow the controller's
//! journal instead of inferring an outcome. The controller can run an older release.

use crate::{AppState, error::ApiError};
use axum::http::StatusCode;
use serde_json::Value;
use std::time::Duration;
#[cfg(test)]
#[path = "controller_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    /// No readable reply arrived. The controller may have accepted the request.
    Unanswered,
    /// The controller answered, but Docker or a registry didn't.
    Unavailable,
    /// Another operation holds what this one needs; nothing changed.
    Contended,
    /// The request was reviewed against a state that no longer exists.
    Changed,
    Missing,
    Refused,
}
#[derive(Debug)]
pub(crate) struct Error {
    pub failure: Failure,
    pub message: String,
}
pub(crate) type Result<T> = std::result::Result<T, Error>;
impl Error {
    /// The same request can succeed, or prove already accepted, later.
    pub fn unsettled(&self) -> bool {
        matches!(
            self.failure,
            Failure::Unanswered | Failure::Unavailable | Failure::Contended
        )
    }
    fn unanswered(lost: Lost) -> Self {
        Self {
            failure: Failure::Unanswered,
            message: match lost {
                Lost::Unreachable => "Thelxinoe can't reach its Docker controller; check that the controller container is running",
                Lost::Late => "The Docker controller took too long to answer; the system may be busy",
            }
            .into(),
        }
    }
    fn replied(status: StatusCode, text: &str) -> Self {
        // Controllers up to 0.0.40 report contention as an ordinary conflict.
        let contended = status == StatusCode::CONFLICT
            && matches!(
                text.trim(),
                "Another Docker operation is active"
                    | "This service or the deployment has an active operation"
                    | "Another release is downloading"
            );
        Self {
            failure: match status {
                _ if contended => Failure::Contended,
                StatusCode::LOCKED | StatusCode::TOO_MANY_REQUESTS => Failure::Contended,
                StatusCode::PRECONDITION_FAILED => Failure::Changed,
                StatusCode::NOT_FOUND => Failure::Missing,
                _ if status.is_server_error() => Failure::Unavailable,
                _ => Failure::Refused,
            },
            message: message(text),
        }
    }
}
impl From<Error> for ApiError {
    fn from(error: Error) -> Self {
        let code = match error.failure {
            Failure::Unanswered | Failure::Unavailable => "dependency_unavailable",
            Failure::Contended => return ApiError::contended(error.message),
            Failure::Changed => "revision_changed",
            Failure::Missing => "not_found",
            Failure::Refused => "conflict",
        };
        ApiError(StatusCode::CONFLICT, code, error.message)
    }
}

/// The controller only returns curated explanations, including for Docker and
/// registry failures; its generic outage texts point to its log instead.
pub(crate) fn message(text: &str) -> String {
    let text = text.trim();
    if matches!(
        text,
        "" | "Docker inspection unavailable" | "Docker is not reachable"
    ) {
        "The Docker controller couldn't complete the request; check that Docker is running and see the controller log".into()
    } else {
        text.chars().take(300).collect()
    }
}

/// What the controller reports at `path`, such as `/updates`.
pub(crate) async fn read(state: &AppState, path: &str) -> Result<Value> {
    exchange(state, &format!("stack{path}"), None, OPERATION).await
}
/// Asks the controller for work. It journals long operations before replying.
pub(crate) async fn send(state: &AppState, path: &str, body: Value) -> Result<Value> {
    // Release validation holds the controller's lock; explain instead of its refusal.
    if !path.starts_with("/product") && crate::product::validating(state) {
        return Err(Error {
            failure: Failure::Contended,
            message: "A server update is being validated; try again in a few minutes".into(),
        });
    }
    exchange(state, &format!("stack{path}"), Some(body), OPERATION).await
}
/// Docker's own evidence at `path`, such as `containers`.
pub(crate) async fn docker(state: &AppState, path: &str) -> Result<Value> {
    exchange(state, &format!("docker/{path}"), None, EVIDENCE).await
}
const OPERATION: Duration = Duration::from_secs(900);
const EVIDENCE: Duration = Duration::from_secs(30);
const REPLY_LIMIT: usize = 16 * 1024 * 1024;

async fn exchange(
    state: &AppState,
    path: &str,
    body: Option<Value>,
    timeout: Duration,
) -> Result<Value> {
    #[cfg(test)]
    let scripted = scripted::reply(state, path, body.as_ref());
    #[cfg(not(test))]
    let scripted = None;
    let reply = match scripted {
        Some(reply) => reply,
        None => match socket(state, path, body, timeout).await {
            // A busy disk can hold Docker's answer back; asking for evidence again is harmless.
            Err(Lost::Late) if timeout == EVIDENCE => socket(state, path, None, timeout).await,
            reply => reply,
        },
    };
    let (status, bytes) = reply.map_err(Error::unanswered)?;
    if !status.is_success() {
        tracing::warn!(
            path,
            status = status.as_u16(),
            "Docker controller request failed"
        );
        return Err(Error::replied(status, &String::from_utf8_lossy(&bytes)));
    }
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_slice(&bytes).map_err(|_| Error {
        failure: Failure::Unanswered,
        message: "The Docker controller returned an invalid response".into(),
    })
}
/// Why no whole reply arrived.
#[derive(Clone, Copy, Debug)]
enum Lost {
    Unreachable,
    Late,
}
impl From<reqwest::Error> for Lost {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Late
        } else {
            Self::Unreachable
        }
    }
}
/// The status and body of one HTTP exchange.
type Reply = std::result::Result<(StatusCode, Vec<u8>), Lost>;

#[cfg(unix)]
async fn socket(state: &AppState, path: &str, body: Option<Value>, timeout: Duration) -> Reply {
    let client = reqwest::Client::builder()
        .unix_socket(state.config.controller_socket.clone())
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(timeout)
        .build()?;
    let url = format!("http://controller/{path}");
    let request = match body {
        Some(body) => client.post(url).json(&body),
        None => client.get(url),
    };
    let mut response = request.send().await?;
    let status = response.status();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > REPLY_LIMIT {
            return Err(Lost::Unreachable);
        }
        bytes.extend(chunk);
    }
    Ok((status, bytes))
}
#[cfg(not(unix))]
async fn socket(_: &AppState, _: &str, _: Option<Value>, _: Duration) -> Reply {
    Err(Lost::Unreachable)
}

/// The controller of tests: replies scripted by path, and the bodies posted to it.
#[cfg(test)]
pub(crate) mod scripted {
    use super::*;
    use serde_json::json;

    tokio::task_local! {
        /// Every request in scope gets no reply, or this refusal.
        pub(crate) static FAILURE: Option<(StatusCode, &'static str)>;
    }
    /// A scripted reply other than a success.
    pub(crate) fn refusal(status: StatusCode, text: &str) -> Value {
        json!({"__refusal":[status.as_u16(),text]})
    }
    /// A request the controller may have accepted, without a reply.
    pub(crate) fn lost() -> Value {
        json!({"__lost":true})
    }
    pub(super) fn reply(state: &AppState, path: &str, body: Option<&Value>) -> Option<Reply> {
        let stack = path.starts_with("stack");
        if stack && let Ok(failure) = FAILURE.try_with(|failure| *failure) {
            return Some(
                failure
                    .map(|(status, text)| (status, text.into()))
                    .ok_or(Lost::Unreachable),
            );
        }
        let path = path.strip_prefix("docker/").unwrap_or(path);
        let mut script = state.managers.docker.lock().unwrap();
        if let Some(body) = body {
            script.insert(format!("posted/{path}"), body.clone());
        }
        let value = script.get(path)?;
        Some(
            if let Some([status, text]) = value["__refusal"].as_array().map(Vec::as_slice) {
                Ok((
                    StatusCode::from_u16(status.as_u64().unwrap() as u16).unwrap(),
                    text.as_str().unwrap().into(),
                ))
            } else if value["__lost"] == true {
                Err(Lost::Unreachable)
            } else if value.is_null() && !stack {
                Ok((StatusCode::NOT_FOUND, Vec::new()))
            } else {
                Ok((StatusCode::OK, value.to_string().into_bytes()))
            },
        )
    }
}
