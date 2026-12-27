mod oidc;
mod passkeys;
#[path = "storage/authentication.rs"]
mod storage;

use crate::{
    AppState,
    accounts::{self, Credentials},
    cookies::{self, Cookie},
    error::{ApiError, Result},
    security,
};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::SocketAddr;
use thelxinoe_auth::{SessionAuthorization, digest, token};
use thelxinoe_core::{Capability, Principal, id, now};
use totp_rs::{Builder, Secret};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/v1/auth/methods", get(options))
        .route("/api/v1/me/auth", get(methods))
        .route("/api/v1/auth/verify", post(verify))
        .route("/api/v1/auth/totp", post(totp_login))
        .route("/api/v1/me/auth/totp/start", post(totp_start))
        .route("/api/v1/me/auth/totp/confirm", post(totp_confirm))
        .route("/api/v1/me/auth/totp", delete(totp_remove))
        .route("/api/v1/me/auth/password", delete(password_remove))
        .route("/api/v1/me/auth/oidc", delete(oidc_remove))
        .route("/api/v1/auth/devices", get(devices))
        .route(
            "/api/v1/auth/sessions/{id}",
            delete(accounts::revoke).patch(rename_session),
        )
        .route(
            "/api/v1/auth/devices/{id}",
            delete(forget).patch(rename_device),
        )
        .route(
            "/api/v1/me/auth/client-passwords",
            get(client_passwords).post(client_create),
        )
        .route(
            "/api/v1/me/auth/client-passwords/{id}",
            delete(client_revoke),
        )
        .route("/api/v1/users/{id}/recovery", post(recover))
        .route("/api/v1/auth/recovery/info", post(recovery_info))
        .route("/api/v1/auth/recovery/enroll", post(recovery_enroll))
        .route("/api/v1/auth/desktop/start", post(desktop_start))
        .route("/api/v1/auth/desktop/info", get(desktop_info))
        .route("/api/v1/auth/desktop/approve", post(desktop_approve))
        .route("/api/v1/auth/desktop/exchange", post(desktop_exchange))
        .route("/api/v1/auth/desktop/cancel", post(desktop_cancel))
        .merge(passkeys::router())
        .merge(oidc::router())
}

fn failure(error: anyhow::Error) -> ApiError {
    match error.downcast_ref::<storage::Fault>() {
        Some(storage::Fault::Unauthorized) => ApiError::unauthorized(),
        Some(storage::Fault::Verify) => ApiError(
            StatusCode::FORBIDDEN,
            "verification_required",
            "Verify your identity to continue".into(),
        ),
        Some(storage::Fault::LastMethod) => {
            ApiError::conflict("Keep at least one working sign-in method")
        }
        Some(storage::Fault::Conflict) => {
            ApiError::conflict("This sign-in method is already configured or unavailable")
        }
        Some(storage::Fault::SelfRecovery) => {
            ApiError::conflict("An administrator cannot create a recovery link for themselves")
        }
        Some(storage::Fault::Invalid(code, message)) => {
            ApiError(StatusCode::BAD_REQUEST, code, (*message).into())
        }
        Some(storage::Fault::State(code, message)) => {
            ApiError(StatusCode::CONFLICT, code, (*message).into())
        }
        None => error.into(),
    }
}
pub(crate) async fn require_fresh(state: &AppState, p: &Principal) -> Result<()> {
    storage::fresh(&state.db, p.clone()).await.map_err(failure)
}
fn label(value: &str) -> Result<String> {
    let v = value.trim();
    if v.is_empty() || v.chars().count() > 100 {
        return Err(ApiError::bad("Enter a name of 1–100 characters"));
    }
    Ok(v.to_owned())
}
fn verified(
    account: &storage::Account,
    verified_at: i64,
    remembered_device_id: Option<String>,
) -> SessionAuthorization {
    SessionAuthorization::Verified {
        user_id: account.id.clone(),
        auth_version: account.version,
        verified_at,
        remembered_device_id,
    }
}
async fn options(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let context = security::request_context(&state.config, &headers, peer)?;
    let provider = storage::provider(&state.db).await?;
    Ok(Json(
        json!({"canonical_url":context.origin,"passkeys":passkeys::webauthn(&state,&context.origin).is_ok(),"oidc":provider.as_ref().map(|p|json!({"label":p.label,"available":oidc::available(&context.origin)})),"server_id":state.server_id.as_str()}),
    ))
}
async fn methods(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<storage::Methods>> {
    let p = security::principal(&state, &headers).await?;
    Ok(Json(storage::methods(&state.db, p).await.map_err(failure)?))
}

#[derive(Serialize, Deserialize)]
struct LoginDetails {
    transport: Option<String>,
    device_name: Option<String>,
}
impl LoginDetails {
    fn credentials(&self) -> Credentials {
        Credentials {
            username: String::new(),
            password: String::new(),
            transport: self.transport.clone(),
            device_name: self.device_name.clone(),
            remember_token: None,
            known_token: None,
        }
    }
}
async fn save_attempt<T: Serialize>(
    state: &AppState,
    kind: &str,
    account: Option<&storage::Account>,
    p: Option<&Principal>,
    binding: Option<&str>,
    payload: &T,
    fresh: bool,
) -> Result<String> {
    let raw = token();
    let hash = digest(&raw);
    let payload = state.secrets.encrypt(
        &format!("auth-attempt:{hash}"),
        &serde_json::to_vec(payload).map_err(anyhow::Error::from)?,
    )?;
    storage::attempt_put(
        &state.db,
        hash,
        storage::Attempt {
            kind: kind.into(),
            user: account.map(|a| a.id.clone()),
            version: account.map(|a| a.version),
            session: p.map(|p| p.session_id.clone()),
            binding: binding.map(digest),
            payload,
        },
        p.cloned(),
        fresh,
    )
    .await
    .map_err(failure)?;
    Ok(raw)
}
fn attempt_payload<T: serde::de::DeserializeOwned>(
    state: &AppState,
    raw: &str,
    a: &storage::Attempt,
) -> Result<T> {
    Ok(serde_json::from_slice(
        &state
            .secrets
            .decrypt(&format!("auth-attempt:{}", digest(raw)), &a.payload)?,
    )
    .map_err(anyhow::Error::from)?)
}
pub(crate) async fn password_login(
    state: &AppState,
    authorization: SessionAuthorization,
    c: &Credentials,
    headers: &HeaderMap,
    secure: bool,
) -> Result<Response> {
    let account = storage::account(&state.db, authorization.user_id().into())
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    if let SessionAuthorization::Password { expected_hash, .. } = &authorization
        && account.password.as_ref() != Some(expected_hash)
    {
        return Err(ApiError::unauthorized());
    }
    if account.totp.as_ref().is_some_and(|(_, enabled)| *enabled) {
        let trust = c
            .remember_token
            .clone()
            .or_else(|| cookies::get(headers, &Cookie::Remember));
        if let Some(raw) = trust.filter(|t| t.len() == 64)
            && let Some(device) =
                storage::remembered(&state.db, account.id.clone(), digest(&raw)).await?
        {
            return accounts::respond_session(
                state,
                verified(&account, 0, Some(device)),
                c,
                headers,
                secure,
                Some(&raw),
            )
            .await;
        }
        let details = LoginDetails {
            transport: c.transport.clone(),
            device_name: c.device_name.clone(),
        };
        if !matches!(
            details.transport.as_deref().unwrap_or("web"),
            "web" | "device"
        ) {
            return Err(ApiError::bad("Unsupported transport"));
        }
        let attempt =
            save_attempt(state, "totp", Some(&account), None, None, &details, false).await?;
        let mut response = Json(json!({"totp_required":true,"attempt":attempt})).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
        Ok(response)
    } else {
        accounts::respond_session(state, authorization, c, headers, secure, None).await
    }
}
fn totp(state: &AppState, account: &storage::Account) -> Result<totp_rs::Totp> {
    let encrypted = &account.totp.as_ref().ok_or_else(ApiError::unauthorized)?.0;
    let secret = state
        .secrets
        .decrypt(&format!("auth-totp:{}", account.id), encrypted)?;
    Builder::new()
        .with_secret(secret)
        .with_account_name(account.username.clone())
        .with_issuer(Some("Thelxinoe"))
        .build()
        .map_err(|_| ApiError::bad("Authenticator is unavailable"))
}
fn totp_step(state: &AppState, account: &storage::Account, code: &str) -> Result<u64> {
    const FORMAT: &str = "Enter the 6-digit code from your authenticator app";
    const INCORRECT: &str =
        "That code is incorrect or expired. Enter the current code from your authenticator app.";
    if code.len() != 6 || !code.bytes().all(|c| c.is_ascii_digit()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "totp_format",
            FORMAT.into(),
        ));
    }
    totp(state, account)?
        .check(code, now() as u64)
        .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "totp_incorrect", INCORRECT.into()))
}
/// Checks a sign-in or verification code, counting failures against the user.
async fn checked_totp_step(
    state: &AppState,
    account: &storage::Account,
    code: &str,
) -> Result<u64> {
    let throttle = format!("totp-account:{}", account.id);
    accounts::reserve_account_attempt(state, &throttle).await?;
    let step = totp_step(state, account, code);
    if step.is_ok() {
        accounts::release_account_attempt(state, throttle).await?;
    }
    step
}
/// Checks a verification password, counting failures against the user as sign-in does.
async fn checked_password(
    state: &AppState,
    account: &storage::Account,
    hash: String,
    password: String,
) -> Result<bool> {
    let throttle = format!("password-account:{}", account.username.to_ascii_lowercase());
    accounts::reserve_account_attempt(state, &throttle).await?;
    let slot = state
        .password_slots
        .clone()
        .acquire_owned()
        .await
        .map_err(anyhow::Error::from)?;
    let valid = password.len() <= 256
        && thelxinoe_auth::verify_password(password, hash, Some(slot)).await?;
    if valid {
        accounts::release_account_attempt(state, throttle).await?;
    }
    Ok(valid)
}
fn sign_in_expired(message: &str) -> ApiError {
    ApiError(StatusCode::UNAUTHORIZED, "sign_in_expired", message.into())
}
#[derive(Deserialize)]
struct TotpLogin {
    attempt: String,
    code: String,
    #[serde(default)]
    remember_device: bool,
}
async fn totp_login(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<TotpLogin>,
) -> Result<Response> {
    const EXPIRED: &str =
        "This sign-in attempt expired or was replaced. Sign in again with your password.";
    let context = security::request_context(&state.config, &headers, peer)?;
    accounts::allow_password_attempt(&state, format!("totp:{}", context.bucket())).await?;
    let hash = digest(&input.attempt);
    let a = storage::attempt(&state.db, hash.clone(), "totp".into(), false)
        .await
        .map_err(|_| sign_in_expired(EXPIRED))?;
    let account = storage::account(
        &state.db,
        a.user.clone().ok_or_else(|| sign_in_expired(EXPIRED))?,
    )
    .await?
    .ok_or_else(|| sign_in_expired(EXPIRED))?;
    let step = match checked_totp_step(&state, &account, &input.code).await {
        Ok(step) => step,
        Err(e) if e.0 == StatusCode::TOO_MANY_REQUESTS => return Err(e),
        Err(e) => {
            if storage::failed_attempt(&state.db, hash).await? >= 5 {
                return Err(sign_in_expired(
                    "Too many incorrect codes. Sign in again with your password.",
                ));
            }
            return Err(e);
        }
    };
    let details: LoginDetails = attempt_payload(&state, &input.attempt, &a)?;
    let remember = input.remember_device.then(token);
    let remembered = remember.as_ref().map(|raw| storage::Remember {
        id: id(),
        hash: digest(raw),
        name: details.device_name.clone().unwrap_or_else(|| {
            if details.transport.as_deref() == Some("device") {
                "Desktop"
            } else {
                "Browser"
            }
            .into()
        }),
    });
    let authorization = storage::finish_totp(
        &state.db,
        hash,
        account.id,
        account.version,
        step,
        remembered,
    )
    .await
    .map_err(|error| match failure(error) {
        ApiError(StatusCode::UNAUTHORIZED, ..) => sign_in_expired(EXPIRED),
        other => other,
    })?;
    accounts::respond_session(
        &state,
        authorization,
        &details.credentials(),
        &headers,
        context.secure,
        remember.as_deref(),
    )
    .await
}
#[derive(Deserialize)]
struct Proof {
    #[serde(default)]
    password: String,
    #[serde(default)]
    code: String,
}
async fn verify(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Proof>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    accounts::allow_password_attempt(&state, format!("verify:{}", p.user.id)).await?;
    let account = storage::account(&state.db, p.user.id.clone())
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let step = if account.totp.as_ref().is_some_and(|(_, enabled)| *enabled) {
        Some(checked_totp_step(&state, &account, &input.code).await?)
    } else {
        let hash = account
            .password
            .clone()
            .ok_or_else(|| ApiError::bad("Verify with a passkey or your identity provider"))?;
        if !checked_password(&state, &account, hash, input.password).await? {
            return Err(ApiError::bad("Password is incorrect"));
        }
        None
    };
    storage::verify(&state.db, p, account.version, step)
        .await
        .map_err(failure)?;
    Ok(Json(json!({"verified":true})))
}
async fn totp_start(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let context = security::request_context(&state.config, &headers, peer)?;
    let p = security::principal(&state, &headers).await?;
    // Name the server too, so entries from several servers stay distinguishable in the app.
    let account_name = url::Url::parse(&context.origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .filter(|host| !host.contains(':'))
        .map_or_else(
            || p.user.username.clone(),
            |host| format!("{}@{host}", p.user.username),
        );
    let secret = Secret::generate();
    let otp = Builder::new()
        .with_secret(secret.clone())
        .with_account_name(account_name.clone())
        .with_issuer(Some("Thelxinoe"))
        .build()
        .map_err(anyhow::Error::from)?;
    let encrypted = state
        .secrets
        .encrypt(&format!("auth-totp:{}", p.user.id), secret.as_ref())?;
    storage::totp_start(&state.db, p, encrypted)
        .await
        .map_err(failure)?;
    Ok(Json(json!({
        "secret": secret.to_base32(),
        "uri": otp.to_url().map_err(anyhow::Error::from)?,
        "issuer": "Thelxinoe",
        "account": account_name,
        "digits": 6,
        "period": 30,
        "algorithm": "SHA1",
    })))
}
#[derive(Deserialize)]
struct Code {
    code: String,
}
async fn totp_confirm(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Code>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    accounts::allow_password_attempt(&state, format!("totp-enroll:{}", p.user.id)).await?;
    let account = storage::account(&state.db, p.user.id.clone())
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    let secret = match &account.totp {
        Some((secret, false)) => secret.clone(),
        Some((_, true)) => {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "totp_enabled",
                "An authenticator app is already enabled for this user.".into(),
            ));
        }
        None => return Err(failure(storage::totp_setup_missing().into())),
    };
    let step = totp_step(&state, &account, &input.code)?;
    storage::totp_confirm(&state.db, p, secret, step)
        .await
        .map_err(failure)?;
    state.notify_events();
    Ok(Json(json!({"saved":true})))
}
async fn remove(
    state: AppState,
    headers: HeaderMap,
    kind: &str,
    key: String,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    storage::remove_method(&state.db, p, kind.into(), key)
        .await
        .map_err(failure)?;
    state.notify_events();
    Ok(Json(json!({"saved":true})))
}
async fn totp_remove(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    remove(state, headers, "totp", String::new()).await
}
async fn password_remove(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    remove(state, headers, "password", String::new()).await
}
async fn oidc_remove(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    remove(state, headers, "oidc", String::new()).await
}
async fn devices(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    Ok(Json(
        json!({"items":storage::devices(&state.db,p,false).await.map_err(failure)?}),
    ))
}
async fn client_passwords(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    Ok(Json(
        json!({"items":storage::devices(&state.db,p,true).await.map_err(failure)?}),
    ))
}
async fn forget(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    storage::forget(&state.db, p, key, false)
        .await
        .map_err(failure)?;
    state.notify_events();
    Ok(Json(json!({"saved":true})))
}
async fn client_revoke(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    storage::forget(&state.db, p, key, true)
        .await
        .map_err(failure)?;
    state.notify_events();
    Ok(Json(json!({"saved":true})))
}
#[derive(Deserialize)]
struct Named {
    name: String,
}
async fn rename_session(
    state: State<AppState>,
    headers: HeaderMap,
    key: Path<String>,
    input: Json<Named>,
) -> Result<Json<Value>> {
    rename(state, headers, key, input, false).await
}
async fn rename_device(
    state: State<AppState>,
    headers: HeaderMap,
    key: Path<String>,
    input: Json<Named>,
) -> Result<Json<Value>> {
    rename(state, headers, key, input, true).await
}
async fn rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(key): Path<String>,
    Json(input): Json<Named>,
    remembered: bool,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    let user = p.user.id.clone();
    let name = label(&input.name)?;
    if !storage::rename(&state.db, p, key, name, remembered)
        .await
        .map_err(failure)?
    {
        return Err(ApiError::not_found());
    }
    state
        .emit(Some(user), "sessions.changed", json!({}))
        .await?;
    Ok(Json(json!({"saved":true})))
}
async fn client_create(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Named>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    let name = label(&input.name)?;
    let raw = token();
    let key = id();
    storage::client_create(&state.db, p, key.clone(), digest(&raw), name)
        .await
        .map_err(failure)?;
    Ok(Json(json!({"id":key,"password":raw})))
}
pub(crate) async fn client_credential(
    state: &AppState,
    username: &str,
    password: &str,
) -> Result<Option<SessionAuthorization>> {
    if password.len() != 64 {
        return Ok(None);
    }
    Ok(storage::client_password(&state.db, username.into(), digest(password)).await?)
}
#[derive(Deserialize)]
struct RecoveryToken {
    token: String,
}
#[derive(Deserialize)]
struct RecoveryEnrollment {
    token: String,
    password: String,
}
async fn recover(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(user): Path<String>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageUsers).await?;
    let raw = token();
    storage::recovery(&state.db, Some(p), user, false, digest(&raw))
        .await
        .map_err(failure)?;
    state.notify_events();
    let base = state
        .config
        .public_url
        .as_ref()
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_default();
    Ok(Json(
        json!({"url":format!("{base}/#recovery={raw}"),"expires_in":600}),
    ))
}
async fn recovery_info(
    State(state): State<AppState>,
    Json(input): Json<RecoveryToken>,
) -> Result<Json<Value>> {
    let account = storage::recovery_account(&state.db, digest(&input.token))
        .await
        .map_err(failure)?;
    Ok(Json(json!({"username":account.username})))
}
async fn recovery_enroll(
    State(state): State<AppState>,
    Json(input): Json<RecoveryEnrollment>,
) -> Result<Json<Value>> {
    let account = storage::recovery_account(&state.db, digest(&input.token))
        .await
        .map_err(failure)?;
    accounts::allow_password_attempt(&state, format!("recovery:{}", account.id)).await?;
    thelxinoe_auth::validate_credentials(&account.username, &input.password)
        .map_err(|e| ApiError::bad(e.to_string()))?;
    let slot = state
        .password_slots
        .clone()
        .acquire_owned()
        .await
        .map_err(anyhow::Error::from)?;
    let hash = thelxinoe_auth::password_hash(input.password, Some(slot)).await?;
    storage::recovery_enroll(&state.db, digest(&input.token), Some(hash), None)
        .await
        .map_err(failure)?;
    Ok(Json(json!({"saved":true})))
}
pub async fn recover_from_host(
    config: crate::config::Config,
    username: String,
) -> anyhow::Result<String> {
    let base = config
        .public_url
        .as_ref()
        .map(|u| u.origin().ascii_serialization())
        .unwrap_or_else(|| {
            // A wildcard bind address is not browsable, and localhost keeps passkey enrollment available.
            if config.bind.ip().is_unspecified() || config.bind.ip().is_loopback() {
                format!("http://localhost:{}", config.bind.port())
            } else {
                format!("http://{}", config.bind)
            }
        });
    let db = thelxinoe_database::Database::open(config.state.join("thelxinoe.sqlite3"))?;
    let raw = token();
    storage::recovery(&db, None, username, true, digest(&raw)).await?;
    db.shutdown().await?;
    Ok(format!("{base}/#recovery={raw}"))
}
async fn desktop_start(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Value>,
) -> Result<Json<Value>> {
    let context = security::request_context(&state.config, &headers, peer)?;
    accounts::allow_password_attempt(&state, format!("desktop:{}", context.bucket())).await?;
    let key = token();
    let raw = token();
    let code = pairing_code();
    let name = label(input["device_name"].as_str().unwrap_or("Desktop"))?;
    let target = if input["purpose"].as_str() == Some("verify") {
        Some(security::principal(&state, &headers).await?)
    } else {
        None
    };
    storage::desktop_start(
        &state.db,
        storage::DesktopRequest {
            key: key.clone(),
            secret: digest(&raw),
            code: digest(&normalized_code(&code)),
            name,
            address: context.address.to_canonical().to_string(),
        },
        target,
    )
    .await
    .map_err(failure)?;
    Ok(Json(
        json!({"request":key,"secret":raw,"code":code,"url":format!("{}/?desktop={key}",context.origin),"server_id":state.server_id.as_str(),"expires_in":300}),
    ))
}
/// A short code the desktop shows and the approving browser must type, so a forwarded
/// approval link alone cannot sign in someone else's desktop.
fn pairing_code() -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let raw = token();
    let code: String = raw
        .as_bytes()
        .chunks(2)
        .take(8)
        .map(|pair| {
            let byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("00"), 16)
                .unwrap_or_default();
            char::from(ALPHABET[usize::from(byte % 32)])
        })
        .collect();
    format!("{}-{}", &code[..4], &code[4..])
}
fn normalized_code(code: &str) -> String {
    code.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}
#[derive(Deserialize)]
struct DesktopRequest {
    request: String,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    code: String,
}
async fn desktop_info(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(input): Query<DesktopRequest>,
) -> Result<Json<Value>> {
    let context = security::request_context(&state.config, &headers, peer)?;
    let info = storage::desktop_info(&state.db, input.request)
        .await
        .map_err(failure)?;
    let same_network = info
        .address
        .parse::<std::net::IpAddr>()
        .is_ok_and(|address| security::client_bucket(address) == context.bucket());
    Ok(Json(json!({
        "name": info.name,
        "verifying": info.verifying,
        "requested_from": info.address,
        "requested_at": info.created_at,
        "same_network": same_network,
        "server_id": state.server_id.as_str(),
    })))
}
async fn desktop_approve(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<DesktopRequest>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    let code = normalized_code(&input.code);
    if code.len() != 8 {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "desktop_code_format",
            "Enter the 8-character code shown in the desktop app".into(),
        ));
    }
    storage::desktop_approve(&state.db, p, input.request, digest(&code))
        .await
        .map_err(failure)?;
    Ok(Json(json!({"approved":true})))
}
async fn desktop_exchange(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<DesktopRequest>,
) -> Result<Response> {
    let context = security::request_context(&state.config, &headers, peer)?;
    let result = storage::desktop_exchange(
        &state.db,
        input.request,
        digest(&input.secret),
        false,
        security::principal(&state, &headers).await.ok(),
    )
    .await
    .map_err(failure)?;
    let (authorization, name) = match result {
        None => return Ok((StatusCode::ACCEPTED, Json(json!({"pending":true}))).into_response()),
        Some(storage::DesktopExchange::Verified) => {
            return Ok(Json(json!({"verified":true})).into_response());
        }
        Some(storage::DesktopExchange::SignIn(auth, name)) => (auth, name),
    };
    accounts::respond_session(
        &state,
        authorization,
        &LoginDetails {
            transport: Some("device".into()),
            device_name: Some(name),
        }
        .credentials(),
        &headers,
        context.secure,
        None,
    )
    .await
}
async fn desktop_cancel(
    State(state): State<AppState>,
    Json(input): Json<DesktopRequest>,
) -> Result<Json<Value>> {
    storage::desktop_exchange(&state.db, input.request, digest(&input.secret), true, None)
        .await
        .map_err(failure)?;
    Ok(Json(json!({"canceled":true})))
}
pub(crate) async fn revoke_session(state: &AppState, p: Principal, key: String) -> Result<()> {
    storage::revoke_session(&state.db, p, key)
        .await
        .map_err(failure)
}
pub(crate) async fn set_password(
    state: &AppState,
    p: Principal,
    hash: String,
    revoke_client_passwords: bool,
) -> Result<()> {
    storage::password(&state.db, p, hash, revoke_client_passwords)
        .await
        .map_err(failure)
}
pub(crate) async fn password_change_proof(
    state: &AppState,
    p: &Principal,
    password: String,
) -> Result<()> {
    match storage::fresh(&state.db, p.clone()).await {
        Ok(()) => return Ok(()),
        Err(error)
            if matches!(
                error.downcast_ref::<storage::Fault>(),
                Some(storage::Fault::Verify)
            ) => {}
        Err(error) => return Err(failure(error)),
    }
    let account = storage::account(&state.db, p.user.id.clone())
        .await?
        .ok_or_else(ApiError::unauthorized)?;
    if account.totp.as_ref().is_some_and(|(_, enabled)| *enabled) {
        return require_fresh(state, p).await;
    }
    if let Some(hash) = account.password.clone() {
        accounts::allow_password_attempt(state, format!("password:{}", p.user.id)).await?;
        if !checked_password(state, &account, hash, password).await? {
            return Err(ApiError::bad("Current password is incorrect"));
        }
        storage::verify(&state.db, p.clone(), account.version, None)
            .await
            .map_err(failure)?;
    }
    require_fresh(state, p).await
}
pub(crate) fn authorize_admin(c: &rusqlite::Connection, p: &Principal) -> anyhow::Result<()> {
    storage::authorize_admin(c, p)
}
pub(crate) use storage::{Revoke, know};
/// Invalidate a user's credentials inside the caller's transaction; see `Revoke`.
pub(crate) fn invalidate_user(
    c: &rusqlite::Connection,
    user: &str,
    revoke: Revoke,
) -> anyhow::Result<()> {
    storage::invalidate(c, user, revoke)
}

#[cfg(test)]
mod tests {
    use super::{Revoke, invalidate_user, normalized_code, pairing_code};

    // Every path that invalidates a user removes the same credentials, desktop pairing
    // requests aimed at the user included; only a recovery removes sign-in methods.
    #[tokio::test]
    async fn invalidating_a_user_leaves_no_session_credential_behind() {
        let temp = tempfile::tempdir().unwrap();
        let db = thelxinoe_database::Database::open(temp.path().join("db")).unwrap();
        let left = db
            .write("test.invalidate", |c| {
                c.execute("INSERT INTO users(id,username,password_hash,role,created_at) VALUES ('u','u','h','user',1),('a','a','h','admin',1)", [])?;
                let seed = |c: &rusqlite::Connection| -> anyhow::Result<()> {
                    c.execute("INSERT OR REPLACE INTO sessions(id,user_id,token_hash,transport,name,created_at,expires_at,last_seen) VALUES ('s','u','t','web','Web',1,9999999999,1)", [])?;
                    c.execute("INSERT OR REPLACE INTO auth_desktop_requests(id,secret_hash,code_hash,name,address,created_at,expires_at,user_id,target_user_id) VALUES ('d','s','c','Desktop','127.0.0.1',1,9999999999,'a','u')", [])?;
                    c.execute("INSERT OR REPLACE INTO auth_known_browsers(token_hash,user_id,expires_at) VALUES ('k','u',9999999999)", [])?;
                    Ok(())
                };
                let count = |c: &rusqlite::Connection| -> anyhow::Result<i64> {
                    Ok(c.query_row("SELECT (SELECT COUNT(*) FROM sessions WHERE user_id='u')+(SELECT COUNT(*) FROM auth_desktop_requests WHERE target_user_id='u')+(SELECT COUNT(*) FROM auth_known_browsers WHERE user_id='u')", [], |r| r.get(0))?)
                };
                let mut left = Vec::new();
                for revoke in [Revoke::Sessions, Revoke::Everything] {
                    seed(c)?;
                    invalidate_user(c, "u", revoke)?;
                    left.push(count(c)?);
                }
                Ok(left)
            })
            .await
            .unwrap();
        assert_eq!(left, [0, 0]);
    }

    // A browser keeps its token while it's known to the user signing in. A token new to that
    // user is replaced, and the users it was known to follow the browser to the new one.
    #[tokio::test]
    async fn a_browser_stays_known_to_each_user_that_signed_in_on_it() {
        let temp = tempfile::tempdir().unwrap();
        let db = thelxinoe_database::Database::open(temp.path().join("db")).unwrap();
        let (kept, rows) = db
            .write("test.know", |c| {
                c.execute("INSERT INTO users(id,username,password_hash,role,created_at) VALUES ('a','a','h','user',1),('b','b','h','user',1)", [])?;
                let kept = [
                    super::know(c, "a", None, "first")?,
                    super::know(c, "a", Some("first"), "unused")?,
                    super::know(c, "b", Some("first"), "second")?,
                    super::know(c, "b", Some("planted"), "third")?,
                ];
                let rows = c
                    .prepare("SELECT token_hash||':'||user_id FROM auth_known_browsers ORDER BY 1")?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((kept, rows))
            })
            .await
            .unwrap();
        assert_eq!(kept, [false, true, false, false]);
        assert_eq!(rows, ["second:a", "second:b", "third:b"]);
    }

    // A remembered device skips the authenticator app code only while in use and within the cap.
    #[tokio::test]
    async fn remembered_devices_lapse_when_unused_or_past_the_cap() {
        let temp = tempfile::tempdir().unwrap();
        let db = thelxinoe_database::Database::open(temp.path().join("db")).unwrap();
        let now = thelxinoe_core::now();
        let day = 86400;
        db.write("test.remembered", move |c| {
            c.execute("INSERT INTO users(id,username,password_hash,role,created_at) VALUES ('u','u','h','user',1)", [])?;
            for (id, created, seen) in [("unused", now - 100 * day, now - 91 * day), ("capped", now - 401 * day, now), ("in-use", now - 100 * day, now - 89 * day)] {
                c.execute(
                    "INSERT INTO auth_remembered_devices(id,user_id,token_hash,name,created_at,last_seen) VALUES (?1,'u',?1,'Browser',?2,?3)",
                    rusqlite::params![id, created, seen],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
        for (device, expected) in [
            ("unused", None),
            ("capped", None),
            ("in-use", Some("in-use")),
        ] {
            let found = super::storage::remembered(&db, "u".into(), device.into()).await;
            assert_eq!(found.unwrap().as_deref(), expected, "{device}");
        }
    }

    #[test]
    fn pairing_codes_are_unambiguous_and_typing_is_forgiving() {
        for _ in 0..200 {
            let code = pairing_code();
            assert_eq!(code.len(), 9);
            assert_eq!(&code[4..5], "-");
            assert!(
                code.chars()
                    .filter(|c| *c != '-')
                    .all(|c| "ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(c))
            );
            assert_eq!(normalized_code(&code.to_lowercase()), code.replace('-', ""));
        }
        assert_eq!(normalized_code(" abcd efgh "), "ABCDEFGH");
    }
}
