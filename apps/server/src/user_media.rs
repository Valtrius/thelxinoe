#[path = "storage/user_media.rs"]
mod storage;

use crate::{
    AppState,
    error::{ApiError, Result},
    security,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use rusqlite::{OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use thelxinoe_core::{Capability, Principal, now};

pub(crate) use storage::validate_tracks;
/// Released desktop apps (API 1) save the music queue before they play a track. They get
/// an empty queue that is never stored, until API_MIN_VERSION drops them.
pub async fn legacy_queue(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    security::principal(&state, &headers).await?;
    Ok(Json(
        json!({"revision":0,"items":[],"current_index":0,"position":0}),
    ))
}
pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(media): Path<String>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    get_for(&state, &p, &media).await.map(Json)
}
pub(crate) async fn get_for(state: &AppState, p: &Principal, media: &str) -> Result<Value> {
    let p = p.clone();
    let media = media.to_owned();
    let result = storage::get_for(p, media, &state.db).await?;
    result.ok_or_else(ApiError::not_found)
}
#[derive(Deserialize)]
pub struct Change {
    pub(crate) favorite: Option<bool>,
    pub(crate) watch_later: Option<bool>,
    pub(crate) watched: Option<bool>,
}
pub async fn set(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(media): Path<String>,
    Json(input): Json<Change>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    set_for(&state, &p, &media, input).await.map(Json)
}
pub(crate) async fn set_for(
    state: &AppState,
    p: &Principal,
    media: &str,
    input: Change,
) -> Result<Value> {
    let keys = crate::media_resources::for_media(&state.db, media).await?;
    let _files = state
        .media_resources
        .read(&keys.iter().map(String::as_str).collect::<Vec<_>>())
        .await;
    let _lease = state.media_operations.read().await;
    let user = p.user.id.clone();
    let mid = media.to_owned();
    match storage::set_for(user, mid, &state.db, input).await? {
        crate::watching::Changed::Done => {}
        crate::watching::Changed::Missing => return Err(ApiError::not_found()),
        crate::watching::Changed::Unsupported | crate::watching::Changed::NoEdition => {
            return Err(ApiError::bad(
                "This state is not supported for this kind of media item",
            ));
        }
    }
    state
        .emit(
            Some(p.user.id.clone()),
            "media-state.changed",
            json!({"media_id":media}),
        )
        .await?;
    get_for(state, p, media).await
}
#[derive(Deserialize)]
pub struct Watched {
    watched: bool,
    /// With an episode: every episode before it in its show too.
    #[serde(default)]
    through: bool,
}
/// Mark every episode of a season, or an episode and the ones before it, at once.
pub async fn set_watched(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(media): Path<String>,
    Json(input): Json<Watched>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    let keys = crate::media_resources::for_media(&state.db, &media).await?;
    let _files = state
        .media_resources
        .read(&keys.iter().map(String::as_str).collect::<Vec<_>>())
        .await;
    let _lease = state.media_operations.read().await;
    let changed = storage::set_watched(
        p.user.id.clone(),
        media.clone(),
        input.watched,
        input.through,
        &state.db,
    )
    .await?;
    let changed = match changed {
        crate::watching::Marked::Missing => return Err(ApiError::not_found()),
        crate::watching::Marked::Unsupported => {
            return Err(ApiError::bad(
                "Mark a season, an episode, or an episode and those before it",
            ));
        }
        crate::watching::Marked::Items(count) => count,
    };
    state
        .emit(
            Some(p.user.id.clone()),
            "media-state.changed",
            json!({"media_id":media}),
        )
        .await?;
    Ok(Json(json!({"episodes":changed})))
}
#[derive(Deserialize)]
pub struct Played {
    file_id: Option<String>,
}
/// The episode to offer when this one finishes, or null.
pub async fn next_episode(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(media): Path<String>,
    Query(played): Query<Played>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::Browse).await?;
    let next = crate::watching::up_next(&state.db, media, played.file_id)
        .await?
        .map(|e| json!({"id":e.id,"title":e.title,"show":e.show,"season":e.season,"number":e.number}));
    Ok(Json(json!({ "next": next })))
}
#[derive(Deserialize)]
pub struct Shelves {
    /// How many cards each shelf holds at most.
    pub limit: Option<usize>,
}
pub async fn home(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<Shelves>,
) -> Result<Json<Value>> {
    let p = security::principal(&state, &headers).await?;
    let mut home = home_for(&state, &p).await?;
    let mut items = home
        .as_object_mut()
        .into_iter()
        .flat_map(|shelves| shelves.values_mut())
        .filter_map(Value::as_array_mut)
        .flat_map(|shelf| {
            shelf.truncate(query.limit.unwrap_or(usize::MAX));
            shelf.iter_mut()
        })
        .collect::<Vec<_>>();
    let grant = crate::grants::artwork(&state, &p).await?;
    crate::library::decorate_cards_with(&state, &p, &mut items, &grant).await?;
    // Home shelves are landscape: cards prefer their title's backdrop over a poster.
    crate::managers::status::decorate(&state, &p, &mut items, &grant).await?;
    Ok(Json(home))
}
pub(crate) async fn home_for(state: &AppState, principal: &Principal) -> Result<Value> {
    let p = principal.clone();
    let result = storage::home_for(p, &state.db).await?;
    Ok(result)
}

/// Episode IDs of Jellyfin's Next up.
pub(crate) async fn next_up(
    state: &AppState,
    p: &Principal,
    query: crate::watching::NextUp,
) -> Result<Vec<String>> {
    Ok(crate::watching::next_up(&state.db, p.user.id.clone(), query).await?)
}

#[cfg(test)]
mod tests {
    use crate::test_support::{call, fixture};
    use axum::http::StatusCode;
    use serde_json::json;

    #[tokio::test]
    async fn released_desktops_still_get_an_empty_queue_before_playing_music() {
        let (_temp, state, cookie) = fixture().await;
        let path = "/api/v1/me/queue/9f7a3a8e-1d2c-4b5e-8f6a-0c1d2e3f4a5b";
        for (method, body) in [
            ("GET", json!(null)),
            (
                "PUT",
                json!({"revision":0,"items":["track"],"current_index":0}),
            ),
        ] {
            let (status, _, queue) = call(&state, path, method, body, &cookie).await;
            assert_eq!(status, StatusCode::OK, "{method}");
            assert_eq!(queue["revision"], 0);
            assert_eq!(queue["items"], json!([]));
        }
        let (status, _, _) = call(&state, path, "GET", json!(null), "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn next_up_cards_carry_the_length_of_their_episode() {
        let (_temp, state, cookie) = fixture().await;
        state.db.write("test.fixture", |db| {
            db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Library','shows','/media/shows')",[])?;
            for (id, kind, parent, sort) in [("show", "show", None, 0), ("season", "season", Some("show"), 1), ("first", "episode", Some("season"), 1), ("second", "episode", Some("season"), 2)] {
                db.execute("INSERT INTO media(id,root_id,kind,parent_id,evidence_key,title,sort_number,created_at) VALUES (?1,'root',?2,?3,?1,?1,?4,1)",rusqlite::params![id,kind,parent,sort])?;
            }
            for media in ["first", "second"] {
                let probe = json!({"format":{"duration":"1500.5"}}).to_string();
                db.execute("INSERT INTO media_files(id,root_id,path,generation,size,modified,fingerprint,probe,scanned_at) VALUES (?1,'root',?1,'g',1,'m',?1,?2,1)",rusqlite::params![media,probe])?;
                db.execute("INSERT INTO media_sources(media_id,file_id) VALUES (?1,?1)",[media])?;
            }
            db.execute("INSERT INTO media_state(user_id,media_id,watched,updated_at) VALUES ('alice','first',1,1)",[])?;
            Ok(())
        }).await.unwrap();
        let (status, _, home) = call(&state, "/api/v1/me/home", "GET", json!(null), &cookie).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(home["next_up"][0]["id"], "second");
        assert_eq!(home["next_up"][0]["duration"], 1500.5);
        let path = "/api/v1/me/home?limit=0";
        let home = call(&state, path, "GET", json!(null), &cookie).await.2;
        assert_eq!(home["next_up"], json!([]));
    }
}
