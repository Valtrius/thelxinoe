//! Device copies: media files a browser keeps so it can play them without the server.
#[path = "device_copy_preparations.rs"]
mod preparations;
#[path = "storage/device_copies.rs"]
mod storage;

pub use preparations::{Preparations, run as prepare};

use crate::{
    AppState,
    error::{ApiError, Result},
    playback, security,
};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};
use thelxinoe_core::{Principal, now};
use thelxinoe_playback::{Options, Source};
use tower::ServiceExt;

#[derive(Deserialize)]
pub struct Start {
    media_id: String,
    file_id: Option<String>,
    options: Options,
    /// The device already waits for this YouTube video's download.
    #[serde(default)]
    waiting: bool,
}

/// Describes the file a device copy of a movie, episode or YouTube video receives. A YouTube
/// video the server has not downloaded is requested first, and the device asks again.
pub async fn start(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Start>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    if let Some(video) = input.media_id.strip_prefix("youtube:") {
        crate::online::downloads::authorize(&state, &p, video).await?;
        match crate::online::downloads::source(&state, video).await {
            Ok(source) => return describe(&state, &p, source, input.options).await.map(Json),
            Err(error) if error.0 == StatusCode::CONFLICT => {
                let requested =
                    !storage::wanted(&state.db, p.user.id.clone(), video.to_owned()).await?;
                // A device that asks again leaves the retries to the server; requesting the
                // download anew would start it over at once.
                match storage::download(&state.db, video.to_owned()).await? {
                    storage::Download::Ended(error) if input.waiting => {
                        return Err(ApiError(StatusCode::CONFLICT, "download_failed", error));
                    }
                    storage::Download::Pending if input.waiting => {}
                    _ => {
                        let _queued =
                            crate::online::downloads::request_for(&state, &p, video.to_owned())
                                .await?;
                    }
                }
                return Ok(Json(json!({"state":"waiting","requested":requested})));
            }
            Err(error) => return Err(error),
        }
    }
    if crate::online::live::domain(&input.media_id) {
        return Err(ApiError::bad("Live streams cannot be saved to a device"));
    }
    let source = playback::source(&state, &input.media_id, input.file_id.as_deref()).await?;
    describe(&state, &p, source, input.options).await.map(Json)
}

/// The file `source` gives a device that plays with `options`, or why it can't have it yet.
async fn describe(
    state: &AppState,
    p: &Principal,
    source: Source,
    mut options: Options,
) -> Result<Value> {
    // Changed on disk before the library noticed: the device asks again after the rescan.
    source
        .validate()
        .await
        .map_err(|e| ApiError(StatusCode::CONFLICT, "media_replaced", e.to_string()))?;
    let duration = source.duration();
    if duration <= 0.0 || !duration.is_finite() {
        return Err(ApiError::conflict(
            "Media duration is unavailable; rescan the library",
        ));
    }
    let prefs = playback::user_preferences(state, p).await?;
    let tracks = source.tracks().await?;
    // A copy holds every text subtitle, so none is chosen to burn in.
    options.subtitle = Some("off".into());
    options.capabilities.burn_subtitles = false;
    playback::session::select_tracks(&tracks, &prefs, &mut options)?;
    let decision = thelxinoe_playback::decision(&source, &options)
        .map_err(|e| ApiError::bad(e.to_string()))?;
    // A copy that needs converting is prepared whole first, as playback would convert it.
    let prepared = if decision.mode == "direct" {
        None
    } else {
        state.transcoding.read().await.check(decision.encoding)?;
        crate::tools::require(state, &["ffmpeg"]).await?;
        match state.device_preparations.prepare(
            &p.user.id,
            &source,
            &options,
            decision.mode,
            decision.encoding,
        ) {
            preparations::Prepared::Preparing(progress) => {
                return Ok(json!({"state":"preparing","progress":progress}));
            }
            preparations::Prepared::Failed(error) => {
                return Err(ApiError(StatusCode::CONFLICT, "preparation_failed", error));
            }
            preparations::Prepared::Ready { id, size } => Some((id, size)),
        }
    };
    let subtitles: Vec<Value> = tracks
        .iter()
        .filter(|t| t.kind == "subtitle" && t.supported)
        .map(|t| json!({"id":t.id,"language":t.language,"title":t.title,"forced":t.forced}))
        .collect();
    // Shown without subtitles turned on, as playback from the server does.
    let forced = thelxinoe_playback::forced_subtitle(&tracks, options.audio).map(|t| &t.id);
    Ok(json!({
        "state": "ready",
        "media_id": source.media_id,
        "file_id": source.id,
        "generation": source.generation,
        "edition": source.edition,
        "size": prepared.as_ref().map_or(source.size, |(_, size)| *size),
        "prepared": prepared.map(|(id, _)| id),
        "duration": duration,
        "video": source.video_codec().is_some(),
        "chapters": thelxinoe_playback::chapters(&source.probe),
        "subtitles": subtitles,
        "forced_subtitle": forced,
    }))
}

#[derive(Deserialize)]
pub struct File {
    media: String,
    file: String,
    generation: String,
    /// The file the server prepared, for a copy it converts.
    prepared: Option<String>,
}

/// The source of a device copy, while it is still the file the copy started from.
async fn current(state: &AppState, p: &Principal, file: &File) -> Result<Source> {
    let source = if let Some(video) = file.media.strip_prefix("youtube:") {
        crate::online::downloads::authorize(state, p, video).await?;
        crate::online::downloads::source(state, video).await?
    } else {
        playback::source(state, &file.media, Some(&file.file)).await?
    };
    // A file replaced on disk before the library noticed would mix two files in one copy.
    if source.id != file.file
        || source.generation != file.generation
        || source.validate().await.is_err()
    {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "media_replaced",
            "The file changed on the server; the copy starts over".into(),
        ));
    }
    Ok(source)
}

/// The file of a device copy, byte ranges included.
pub async fn file(
    State(state): State<AppState>,
    Query(file): Query<File>,
    request: Request,
) -> Result<Response> {
    let p = security::principal(&state, request.headers()).await?;
    let source = current(&state, &p, &file).await?;
    let path = match &file.prepared {
        None => source.path.clone(),
        Some(id) => {
            // The end of the range asked for; none for the rest of the file.
            let end = request
                .headers()
                .get(header::RANGE)
                .and_then(|range| range.to_str().ok()?.rsplit_once('-')?.1.parse().ok());
            state
                .device_preparations
                .file(&p.user.id, id, &source, end)
                .ok_or_else(|| {
                    // Forgotten after a restart or a day: it is prepared again.
                    ApiError(
                        StatusCode::CONFLICT,
                        "media_replaced",
                        "The server no longer has this prepared file; the copy starts over".into(),
                    )
                })?
        }
    };
    let mut response = tower_http::services::ServeFile::new(&path)
        .oneshot(request)
        .await
        .map_err(anyhow::Error::from)?
        .map(Body::new);
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        thelxinoe_playback::media_type(&path)
            .parse()
            .map_err(anyhow::Error::from)?,
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    Ok(response)
}

/// A text subtitle of a device copy, as WebVTT.
pub async fn subtitle(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(track): Path<String>,
    Query(file): Query<File>,
) -> Result<Response> {
    let p = security::principal(&state, &headers).await?;
    let source = current(&state, &p, &file).await?;
    playback::subtitle_file(&state, &source, &track, None).await
}

#[derive(Deserialize)]
pub struct Withdraw {
    media_id: String,
    /// The copy filed the YouTube download request itself.
    #[serde(default = "filed")]
    request: bool,
}
fn filed() -> bool {
    true
}

/// Drops what the server prepared for a device copy that is complete or cancelled, and the
/// download request a device copy of a YouTube video filed: the server's copy goes when
/// nothing else keeps it.
pub async fn withdraw(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Withdraw>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    state
        .device_preparations
        .withdraw(&p.user.id, &input.media_id);
    let Some(video) = input
        .media_id
        .strip_prefix("youtube:")
        .filter(|_| input.request)
    else {
        return Ok(Json(json!({"withdrawn":true})));
    };
    crate::online::downloads::authorize(&state, &p, video).await?;
    storage::withdraw(&state.db, p.user.id.clone(), video.to_owned()).await?;
    state
        .emit(None, "online.download.changed", json!({"video_id":video}))
        .await?;
    Ok(Json(json!({"withdrawn":true})))
}

/// The file a device copy plays.
#[derive(Deserialize)]
pub struct Copied {
    media_id: String,
    file_id: String,
    generation: String,
    edition: String,
    duration: f64,
}
impl Copied {
    fn validate(&self) -> Result<()> {
        if !self.duration.is_finite() || self.duration <= 0.0 {
            return Err(ApiError::bad("Invalid duration"));
        }
        if crate::online::live::domain(&self.media_id) {
            return Err(ApiError::bad("Live streams cannot be saved to a device"));
        }
        Ok(())
    }
    /// The YouTube video it is, if it is one.
    async fn video(&self, state: &AppState, p: &Principal) -> Result<Option<&str>> {
        let video = self.media_id.strip_prefix("youtube:");
        if let Some(video) = video {
            crate::online::downloads::authorize(state, p, video).await?;
        }
        Ok(video)
    }
}

#[derive(Deserialize)]
pub struct Play {
    #[serde(flatten)]
    copy: Copied,
    position: Option<f64>,
}

/// Starts a playback session for a device copy that plays on the device. It reports
/// progress like any session, but the server streams nothing, so the file it copied may be
/// gone or replaced.
pub async fn play(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<Play>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    input.copy.validate()?;
    if input
        .position
        .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        return Err(ApiError::bad("Invalid playback position"));
    }
    let video = input.copy.video(&state, &p).await?.map(str::to_owned);
    let id = thelxinoe_core::id();
    let _lifecycle = state.playback_lifecycle.write(&[&id]).await;
    let position = storage::start(
        &state.db,
        storage::Session {
            id: id.clone(),
            user: p.user.id.clone(),
            auth: p.session_id.clone(),
            video,
            copy: input.copy,
            position: input.position,
            state: "ready",
            at: now(),
        },
    )
    .await?
    .ok_or_else(ApiError::not_found)?;
    Ok(Json(json!({"id":id,"position":position})))
}

/// Playback of a device copy that happened away from the server.
#[derive(Deserialize)]
pub struct Played {
    /// Chosen by the device, so sending it again records nothing new.
    id: String,
    #[serde(flatten)]
    copy: Copied,
    /// Milliseconds since the epoch.
    started_at: i64,
    ended_at: i64,
    position: f64,
    active_seconds: f64,
}

#[derive(Deserialize)]
pub struct PlayedBatch {
    items: Vec<Played>,
}

/// Records playback of device copies that happened while the server was unreachable, as
/// history, statistics and resume points. A resume point or watched mark changed on the
/// server since that playback stays. Each answer says whether the item is recorded now, or
/// was before; an item whose media is gone is dropped.
pub async fn played(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<PlayedBatch>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    if input.items.len() > 100 {
        return Err(ApiError::bad("Send at most 100 items at once"));
    }
    let mut results = Vec::new();
    let mut changed = false;
    for item in input.items {
        let recorded = record(&state, &p, item).await?;
        changed |= recorded.1;
        results.push(json!({"id":recorded.0,"recorded":recorded.1}));
    }
    if changed {
        state.notify_events();
    }
    Ok(Json(json!({"items":results})))
}

/// Records one item; returns its ID and whether it changed anything.
async fn record(state: &AppState, p: &Principal, item: Played) -> Result<(String, bool)> {
    item.copy.validate()?;
    let wall = now() * 1000;
    if !uuid(&item.id)
        || item.started_at > item.ended_at
        || item.ended_at > wall + 60_000
        || item.started_at < wall - 366 * 86_400_000
        || !item.position.is_finite()
        || item.position < 0.0
        || !item.active_seconds.is_finite()
        || item.active_seconds < 0.0
    {
        return Err(ApiError::bad("Invalid playback"));
    }
    let video = match item.copy.video(state, p).await {
        Ok(video) => video.map(str::to_owned),
        Err(error) if error.0 == StatusCode::NOT_FOUND => return Ok((item.id, false)),
        Err(error) => return Err(error),
    };
    let ended_at = item.ended_at.min(wall);
    let id = item.id.clone();
    let recorded = storage::record(
        &state.db,
        storage::Session {
            id: id.clone(),
            user: p.user.id.clone(),
            auth: p.session_id.clone(),
            video,
            position: Some(item.position.min(item.copy.duration)),
            copy: item.copy,
            state: "stopped",
            at: item.started_at.min(ended_at) / 1000,
        },
        ended_at,
        item.active_seconds,
    )
    .await?;
    Ok((id, recorded))
}

fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.char_indices().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
