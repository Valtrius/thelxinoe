//! Public extraction never receives provider credentials or browser state.

use super::{
    network::{self, Family, Verdict},
    process, sync, tools,
};
use crate::{
    AppState,
    error::{ApiError, Result},
};
use serde_json::Value;
use std::{ffi::OsString, future::Future, time::Duration};

/// Extraction usually takes one to five seconds; a user will not wait minutes.
pub(super) const EXTRACTION: Duration = Duration::from_secs(30);

/// Signed media addresses only work from the returned address family.
pub(super) async fn with_metadata<T, F, Fut>(
    state: &AppState,
    id: &str,
    inspect: F,
) -> Result<(T, Family)>
where
    F: Fn(Value, Family) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    if !sync::identifier(id, 11) {
        return Err(ApiError::bad("Invalid YouTube video"));
    }
    // A short wait lets a playback request follow another extraction.
    let _slot = tokio::time::timeout(Duration::from_secs(20), state.online.extraction.acquire())
        .await
        .ok()
        .and_then(|permit| permit.ok())
        .ok_or_else(|| ApiError::conflict("Both extraction slots are busy; try again shortly"))?;
    let bundle = tools::ready(state).await?;
    let families = network::families(state).await?;
    let verdict = |error: &ApiError| Verdict::of(error.1);
    let attempt = network::attempt(state, families, verdict, |family| {
        let bundle = &bundle;
        let inspect = &inspect;
        async move {
            let result = match extract(state, bundle, id, family).await {
                Ok(metadata) => inspect(metadata, family).await,
                Err(error) => Err(error),
            };
            if let Err(error) = &result {
                tracing::warn!(
                    video = id,
                    family = family.as_str(),
                    cause = error.1,
                    "YouTube extraction failed"
                );
            }
            result
        }
    });
    Ok(attempt.await?)
}
async fn extract(
    state: &AppState,
    bundle: &tools::OnlineSnapshot,
    id: &str,
    family: Family,
) -> Result<Value> {
    if let Some(response) = state
        .online
        .youtube_worker
        .resolve(bundle, id, family)
        .await
        .map_err(|_| ApiError::conflict("Public extraction failed or timed out; try again later"))?
    {
        return match response.get("metadata") {
            Some(metadata) => Ok(metadata.clone()),
            None => Err(extraction_error(match response["error"].as_str() {
                Some("extractor_authentication_required") => "extractor_authentication_required",
                Some("network_blocked") => "network_blocked",
                Some("unavailable") => "unavailable",
                _ => "extraction_failed",
            })),
        };
    }
    tools::verify(&bundle.yt_dlp).await?;
    tools::verify(&bundle.deno).await?;
    let args = arguments(bundle, id, family);
    let output = process::run(
        state.tools.temporary()?,
        &bundle.yt_dlp.path,
        &args,
        EXTRACTION,
        8 * 1024 * 1024,
    )
    .await
    .map_err(|_| ApiError::conflict("Public extraction failed or timed out; try again later"))?;
    if !output.success {
        let code = failure(&output.stderr);
        return Err(extraction_error(code));
    }
    let metadata: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| ApiError::conflict("The extractor returned invalid metadata"))?;
    if metadata["id"].as_str() != Some(id) {
        return Err(ApiError::conflict(
            "The extractor returned a different video",
        ));
    }
    Ok(metadata)
}
fn extraction_error(code: &'static str) -> ApiError {
    ApiError(
        axum::http::StatusCode::CONFLICT,
        code,
        match code {
            "extractor_authentication_required" => {
                "Extractor authentication required; this video cannot be played with public access"
            }
            "unavailable" => "This video is unavailable with public access",
            _ => "Public extraction failed; try again later",
        }
        .into(),
    )
}
pub(super) fn arguments(bundle: &tools::OnlineSnapshot, id: &str, family: Family) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--ignore-config",
        "--no-plugin-dirs",
        "--no-cache-dir",
        "--no-cookies",
        "--no-cookies-from-browser",
        "--no-playlist",
        "--no-remote-components",
        "--no-js-runtimes",
        "--js-runtimes",
    ]
    .into_iter()
    .map(Into::into)
    .collect();
    let mut runtime = OsString::from("deno:");
    runtime.push(&bundle.deno.path);
    args.push(runtime);
    args.extend(
        [
            family.flag(),
            "--socket-timeout",
            "15",
            "--retries",
            "2",
            "--extractor-retries",
            "2",
            "--dump-single-json",
            "--skip-download",
            "--",
            &format!("https://www.youtube.com/watch?v={id}"),
        ]
        .into_iter()
        .map(Into::into),
    );
    args
}
/// YouTube can refuse an address the media while still answering its extraction.
const MEDIA_FORBIDDEN: &str = "unable to download video data: http error 403";
pub(super) fn failure(stderr: &[u8]) -> &'static str {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    // YouTube's bot check also asks to sign in, and its rate limit calls the video
    // unavailable, but both reject the network.
    if [
        "not a bot",
        "captcha",
        "try again later",
        "http error 429",
        MEDIA_FORBIDDEN,
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        "network_blocked"
    } else if [
        "sign in",
        "login required",
        "log in",
        "use --cookies",
        "members-only",
        "private video",
        "confirm your age",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        "extractor_authentication_required"
    } else if [
        "video unavailable",
        "not available",
        "has been removed",
        "copyright",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        "unavailable"
    } else {
        "extraction_failed"
    }
}
/// The kind of failure for the server log, as yt-dlp's own words can carry URLs and tokens.
pub(super) fn cause(stderr: &[u8]) -> &'static str {
    let failure = failure(stderr);
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if text.contains(MEDIA_FORBIDDEN) {
        "media_forbidden"
    } else if failure != "extraction_failed" {
        failure
    } else if text.contains("timed out") {
        "timeout"
    } else if [
        "unable to connect",
        "failed to resolve",
        "failed to establish",
        "unreachable",
        "connection refused",
        "connection reset",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        "connection_failed"
    } else {
        failure
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logged_causes_tell_network_failures_apart() {
        for (stderr, expected) in [
            (
                "ERROR: Sign in to confirm you're not a bot",
                "network_blocked",
            ),
            (
                "ERROR: unable to download video data: HTTP Error 403: Forbidden",
                "media_forbidden",
            ),
            (
                "ERROR: Unable to download API page: The read operation timed out",
                "timeout",
            ),
            (
                "ERROR: [Errno 101] Network is unreachable",
                "connection_failed",
            ),
            (
                "ERROR: HTTP Error 503 for https://secret.test/",
                "extraction_failed",
            ),
        ] {
            assert_eq!(cause(stderr.as_bytes()), expected, "{stderr}");
        }
    }
    #[test]
    fn authentication_failures_are_explicit_and_redacted() {
        assert_eq!(
            failure(b"ERROR: Sign in to confirm your age. secret=private"),
            "extractor_authentication_required"
        );
        assert_eq!(
            failure(
                "ERROR: [youtube] abc: Sign in to confirm you\u{2019}re not a bot. Use --cookies"
                    .as_bytes()
            ),
            "network_blocked"
        );
        assert_eq!(
            failure(b"ERROR: [youtube] abc: Video unavailable. This content isn't available, try again later. The current session has been rate-limited by YouTube for up to an hour."),
            "network_blocked"
        );
        assert_eq!(
            failure(b"ERROR: unable to download video data: HTTP Error 429: Too Many Requests"),
            "network_blocked"
        );
        assert_eq!(
            failure(b"ERROR: unable to download video data: HTTP Error 403: Forbidden"),
            "network_blocked"
        );
        assert_eq!(
            failure(b"ERROR: Unable to download API page: HTTP Error 403: Forbidden"),
            "extraction_failed"
        );
        assert_eq!(failure(b"ERROR: Video unavailable"), "unavailable");
        assert_eq!(
            failure(b"HTTP Error 503 with secret URL"),
            "extraction_failed"
        );
    }
}
