use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub &'static str, pub String);
pub type Result<T> = std::result::Result<T, ApiError>;
impl ApiError {
    pub fn bad(message: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, "invalid_request", message.into())
    }
    pub fn unauthorized() -> Self {
        Self(
            StatusCode::UNAUTHORIZED,
            "unauthenticated",
            "Please sign in".into(),
        )
    }
    /// The request's own session is missing, expired or revoked: the only 401 after which
    /// clients sign out. Other refusals keep their own codes.
    pub fn session_expired() -> Self {
        Self(
            StatusCode::UNAUTHORIZED,
            "session_expired",
            "Please sign in".into(),
        )
    }
    pub fn forbidden() -> Self {
        Self(
            StatusCode::FORBIDDEN,
            "forbidden",
            "This action requires additional permissions".into(),
        )
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, "conflict", message.into())
    }
    /// Something else holds what this work needs; the same request succeeds once it ends.
    pub fn contended(message: impl Into<String>) -> Self {
        Self(StatusCode::CONFLICT, "operation_contended", message.into())
    }
    pub fn is_contended(&self) -> bool {
        self.1 == "operation_contended"
    }
    pub fn not_found() -> Self {
        Self(
            StatusCode::NOT_FOUND,
            "not_found",
            "This resource no longer exists".into(),
        )
    }
}
impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        if error.is::<thelxinoe_database::AccessError>() {
            return Self(
                StatusCode::SERVICE_UNAVAILABLE,
                "database_unavailable",
                "Database is busy or shutting down. Try again shortly.".into(),
            );
        }
        tracing::error!(error_type = %error.root_cause(), "Internal operation failed");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "The operation failed. Check server health and try again.".into(),
        )
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(json!({"error":{"code":self.1,"message":self.2}})),
        )
            .into_response()
    }
}
