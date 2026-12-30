#[path = "storage/library.rs"]
mod storage;

use crate::{
    AppState,
    error::{ApiError, Result},
    managers::status::Facts,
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
use thelxinoe_core::{Capability, id, now};

pub async fn roots(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageLibrary).await?;
    let watching = state
        .library_watch
        .lock()
        .map(|watching| watching.clone())
        .unwrap_or_default();
    let mut items = json!(thelxinoe_catalog::roots(&state.db).await?);
    for item in items.as_array_mut().into_iter().flatten() {
        item["watching"] = json!(item["id"].as_str().and_then(|id| watching.get(id)));
    }
    Ok(Json(
        json!({"items":items,"media_mount":state.config.media}),
    ))
}
#[derive(Deserialize)]
pub struct NewRoot {
    name: String,
    kind: String,
    path: String,
}
pub async fn add_root(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(input): Json<NewRoot>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageLibrary).await?;
    if input.name.trim().is_empty()
        || input.name.len() > 100
        || !matches!(input.kind.as_str(), "movies" | "shows" | "music")
    {
        return Err(ApiError::bad(
            "Enter a library folder name and choose its library",
        ));
    }
    let path =
        thelxinoe_catalog::approved_path(std::path::Path::new(&input.path), &state.config.media)
            .map_err(|e| ApiError::bad(e.to_string()))?;
    let root_id = id();
    let rid = root_id.clone();
    let path = path.to_string_lossy().to_string();
    let added = storage::add_root(&state.db, input, p, rid, path).await?;
    if !added {
        return Err(ApiError::conflict("Library folders cannot overlap"));
    }
    enqueue_scan(&state, &root_id).await?;
    Ok(Json(json!({"id":root_id})))
}
#[derive(Deserialize)]
pub struct RootChange {
    name: String,
}
/// Only the name changes. Every media item's identity comes from the folder's location and
/// library, so changing either is adding the folder again.
pub async fn rename_root(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(root_id): Path<String>,
    Json(input): Json<RootChange>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageLibrary).await?;
    if input.name.trim().is_empty() || input.name.len() > 100 {
        return Err(ApiError::bad("Enter a library folder name"));
    }
    if !storage::rename_root(&state.db, p, root_id.clone(), input.name).await? {
        return Err(ApiError::not_found());
    }
    state
        .emit(None, "catalog.changed", json!({"root_id":root_id}))
        .await?;
    Ok(Json(json!({"saved":true})))
}
/// Removes a library folder and its media items, with everyone's state for them. Files on
/// disk and playback history stay. Media operations in progress finish first, and a running
/// scan of the folder stops without writing.
pub async fn remove_root(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(root_id): Path<String>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::ManageLibrary).await?;
    // It forgets every user's progress and favorites in the folder, as deleting a user does.
    crate::authentication::require_fresh(&state, &p).await?;
    let _lease = state.media_operations.write().await;
    if !storage::remove_root(&state.db, p, root_id.clone()).await? {
        return Err(ApiError::not_found());
    }
    state
        .emit(None, "catalog.changed", json!({"root_id":root_id}))
        .await?;
    Ok(Json(json!({"deleted":true})))
}
pub async fn enqueue_scan(state: &AppState, root_id: &str) -> anyhow::Result<String> {
    let root_id = root_id.to_string();
    storage::enqueue_scan(root_id, &state.db).await
}
pub async fn scan(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(root_id): Path<String>,
) -> Result<Json<Value>> {
    security::require(&state, &headers, Capability::ManageLibrary).await?;
    if !thelxinoe_catalog::roots(&state.db)
        .await?
        .iter()
        .any(|r| r.id == root_id)
    {
        return Err(ApiError::not_found());
    }
    Ok(Json(json!({"job_id":enqueue_scan(&state,&root_id).await?})))
}
#[derive(Deserialize, Default)]
pub struct Browse {
    kind: Option<String>,
    parent: Option<String>,
    /// Everything under this item, two levels down: an artist's tracks, a show's
    /// episodes.
    ancestor: Option<String>,
    q: Option<String>,
    collection: Option<i64>,
    /// Top-level movie and show lists are sorted and filtered by these. Other lists
    /// keep their natural order unless a sort is named.
    sort: Option<Sort>,
    #[serde(default)]
    order: Order,
    watch: Option<String>,
    availability: Option<String>,
    series: Option<Series>,
    genre: Option<String>,
    /// A page of the list: how many items it skips and holds.
    #[serde(default)]
    offset: u32,
    limit: Option<u32>,
    /// Leaves out what only an item's own page shows.
    #[serde(default)]
    brief: bool,
}
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sort {
    #[default]
    Title,
    Year,
    Added,
    Rating,
    Size,
    Runtime,
    Released,
    Episodes,
    LastAired,
    NextAiring,
}
#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Order {
    #[default]
    Asc,
    Desc,
}
#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Series {
    Continuing,
    Ended,
}
const WATCH: [&str; 3] = ["unwatched", "in_progress", "watched"];
const AVAILABILITY: [&str; 4] = ["downloaded", "downloading", "upcoming", "not_downloaded"];
/// A page holds this many items unless the request asks for another size.
const PAGE: u32 = 500;

pub async fn browse(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(input): Query<Browse>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::Browse).await?;
    if let Some(kind) = input
        .kind
        .clone()
        .filter(|kind| matches!(kind.as_str(), "movie" | "show") && input.parent.is_none())
    {
        return Ok(Json(titles(&state, &p, &kind, input).await?));
    }
    let limit = input.limit.unwrap_or(PAGE);
    let brief = input.brief;
    let (mut items, total) = storage::browse(&state.db, input, limit).await?;
    let grant = crate::grants::artwork(&state, &p).await?;
    decorate_cards_with(
        &state,
        &p,
        &mut items.iter_mut().collect::<Vec<_>>(),
        &grant,
    )
    .await?;
    crate::managers::status::decorate(
        &state,
        &p,
        &mut items.iter_mut().collect::<Vec<_>>(),
        &grant,
    )
    .await?;
    items.retain(visible_in_library);
    if brief {
        for item in &mut items {
            item["metadata"] = json!({});
            item["overview"] = Value::Null;
        }
    }
    Ok(Json(json!({"items":items,"total":total})))
}

fn visible_in_library(item: &Value) -> bool {
    item["kind"] != "movie" || item["available"] == true || !item["status"].is_null()
}

/// A movie or show card and what its list is sorted and filtered by.
struct Shelved {
    card: Value,
    title: String,
    facts: Facts,
    watch: &'static str,
    availability: Vec<&'static str>,
}
impl Shelved {
    fn new(card: Value, facts: Facts, started: bool) -> Self {
        let watch = if card["watched"] == true {
            "watched"
        } else if started {
            "in_progress"
        } else {
            "unwatched"
        };
        let mut availability = Vec::new();
        if card["available"] == true {
            availability.push("downloaded");
        }
        match card["status"]["state"].as_str() {
            Some("downloading" | "queued") => availability.push("downloading"),
            Some("upcoming") => availability.push("upcoming"),
            _ => {}
        }
        if availability.is_empty() {
            availability.push("not_downloaded");
        }
        Self {
            title: card["title"].as_str().unwrap_or_default().to_lowercase(),
            card,
            facts,
            watch,
            availability,
        }
    }
    fn ended(&self) -> bool {
        self.card["ended"] == true
    }
    /// The card with what its list can be sorted by, so it shows the value it is. The
    /// metadata the list was filtered by stays here: a title's page reads its own.
    fn into_card(self) -> Value {
        let Self {
            mut card, facts, ..
        } = self;
        if let Some(fields) = card.as_object_mut() {
            fields.remove("metadata");
            fields.remove("overview");
        }
        let sorted = [
            ("added", json!(facts.added)),
            ("rating", json!(facts.rating)),
            ("size", json!(facts.size)),
            ("runtime", json!(facts.runtime)),
            ("released", json!(facts.released)),
            ("episodes", json!(facts.episodes)),
            ("last_aired", json!(facts.last_aired)),
            ("next_airing", json!(facts.next_airing)),
        ];
        for (key, value) in sorted {
            if !value.is_null() {
                card[key] = value;
            }
        }
        card
    }
}

/// A comma-separated choice among `names`; none means all of them.
fn chosen<'a>(value: &'a Option<String>, names: &[&str]) -> Result<Option<Vec<&'a str>>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let chosen = value.split(',').collect::<Vec<_>>();
    if chosen.iter().any(|choice| !names.contains(choice)) {
        return Err(ApiError::bad(format!("Choose among {}", names.join(", "))));
    }
    Ok(Some(chosen))
}

fn tally(
    shelf: &[Shelved],
    names: &[&'static str],
    matches: impl Fn(&Shelved, &str) -> bool,
) -> std::collections::BTreeMap<&'static str, usize> {
    names
        .iter()
        .map(|name| {
            (
                *name,
                shelf.iter().filter(|entry| matches(entry, name)).count(),
            )
        })
        .collect()
}

/// Missing values sort last in either direction.
fn by<T: PartialOrd>(a: Option<T>, b: Option<T>, order: Order) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(a), Some(b)) => {
            let ordering = a.partial_cmp(&b).unwrap_or(Ordering::Equal);
            if order == Order::Desc {
                ordering.reverse()
            } else {
                ordering
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Every top-level movie or show, the library's own and the Radarr or Sonarr titles it
/// has no files for, filtered and sorted before the page is cut. Counts cover what the
/// search and collection match, so each filter shows how much it would keep.
async fn titles(
    state: &AppState,
    p: &thelxinoe_core::Principal,
    kind: &str,
    input: Browse,
) -> Result<Value> {
    let watch = chosen(&input.watch, &WATCH)?;
    let availability = chosen(&input.availability, &AVAILABILITY)?;
    let grant = crate::grants::artwork(state, p).await?;
    let (mut cards, files): (Vec<_>, Vec<_>) = storage::titles(&state.db, kind.to_owned())
        .await?
        .into_iter()
        .unzip();
    let presentation =
        present_cards(state, p, &mut cards.iter_mut().collect::<Vec<_>>(), &grant).await?;
    let mut managed = crate::managers::status::decorate_titles(
        state,
        p,
        &mut cards.iter_mut().collect::<Vec<_>>(),
        &grant,
    )
    .await?;
    let mut shelf = cards
        .into_iter()
        .zip(files)
        .filter(|(card, _)| visible_in_library(card))
        .map(|(mut card, files)| {
            let metadata = &card["metadata"];
            let manager = card["id"]
                .as_str()
                .and_then(|id| managed.remove(id))
                .unwrap_or_default();
            let facts = Facts {
                rating: metadata["vote_average"]
                    .as_f64()
                    .filter(|v| v.is_finite() && *v > 0.0),
                genres: metadata["genres"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|genre| genre.as_str().or(genre["name"].as_str()))
                    .map(str::to_owned)
                    .collect(),
                runtime: metadata["runtime"]
                    .as_i64()
                    .filter(|v| *v > 0)
                    .or(manager.runtime),
                released: manager
                    .released
                    .or_else(|| crate::managers::status::day(metadata["release_date"].as_str())),
                last_aired: manager.last_aired,
                next_airing: manager.next_airing,
                ..files
            };
            if kind == "show" {
                card["ended"] = json!(crate::managers::status::ended(metadata["status"].as_str()));
            }
            let started = card["id"]
                .as_str()
                .and_then(|id| presentation.get(id))
                .is_some_and(|presented| presented.started);
            Shelved::new(card, facts, started)
        })
        .collect::<Vec<_>>();
    shelf.extend(
        crate::managers::status::virtual_titles(state, p, kind, &grant)
            .await?
            .into_iter()
            .map(|(card, facts)| Shelved::new(card, facts, false)),
    );
    let mut genres = shelf
        .iter()
        .flat_map(|entry| entry.facts.genres.iter().cloned())
        .collect::<Vec<_>>();
    genres.sort_by_key(|genre| genre.to_lowercase());
    genres.dedup();
    let q = input.q.as_deref().map(str::to_lowercase);
    shelf.retain(|entry| {
        q.as_deref().is_none_or(|q| entry.title.contains(q))
            && input.collection.is_none_or(|collection| {
                entry.card["metadata"]["belongs_to_collection"]["id"].as_i64() == Some(collection)
            })
    });
    let mut counts = json!({
        "watch": tally(&shelf, &WATCH, |entry, name| entry.watch == name),
        "availability": tally(&shelf, &AVAILABILITY, |entry, name| {
            entry.availability.contains(&name)
        }),
    });
    if kind == "show" {
        counts["series"] = json!(tally(&shelf, &["continuing", "ended"], |entry, name| {
            entry.ended() == (name == "ended")
        }));
    }
    shelf.retain(|entry| {
        watch
            .as_ref()
            .is_none_or(|watch| watch.contains(&entry.watch))
            && availability.as_ref().is_none_or(|availability| {
                entry.availability.iter().any(|a| availability.contains(a))
            })
            && (kind != "show"
                || input
                    .series
                    .is_none_or(|series| entry.ended() == (series == Series::Ended)))
            && input
                .genre
                .as_ref()
                .is_none_or(|genre| entry.facts.genres.contains(genre))
    });
    // Stable, so library items keep their place before Radarr and Sonarr titles they tie.
    shelf.sort_by(|a, b| {
        let title = a.title.cmp(&b.title);
        let (x, y, order) = (&a.facts, &b.facts, input.order);
        match input.sort.unwrap_or_default() {
            Sort::Title if order == Order::Desc => return title.reverse(),
            Sort::Title => return title,
            Sort::Year => by(a.card["year"].as_i64(), b.card["year"].as_i64(), order),
            Sort::Added => by(x.added, y.added, order),
            Sort::Rating => by(x.rating, y.rating, order),
            Sort::Size => by(x.size, y.size, order),
            Sort::Runtime => by(x.runtime, y.runtime, order),
            Sort::Released => by(x.released, y.released, order),
            Sort::Episodes => by(x.episodes, y.episodes, order),
            Sort::LastAired => by(x.last_aired, y.last_aired, order),
            Sort::NextAiring => by(x.next_airing, y.next_airing, order),
        }
        .then(title)
    });
    let total = shelf.len();
    let items = shelf
        .into_iter()
        .skip(input.offset as usize)
        .take(input.limit.unwrap_or(PAGE) as usize)
        .map(Shelved::into_card)
        .collect::<Vec<_>>();
    Ok(json!({"items":items,"total":total,"counts":counts,"genres":genres}))
}
/// Resolve cached art from the item, album or show in one bounded query.
pub(crate) async fn decorate_cards_with(
    state: &AppState,
    p: &thelxinoe_core::Principal,
    items: &mut [&mut Value],
    grant: &str,
) -> Result<()> {
    present_cards(state, p, items, grant).await.map(drop)
}
async fn present_cards(
    state: &AppState,
    p: &thelxinoe_core::Principal,
    items: &mut [&mut Value],
    grant: &str,
) -> Result<std::collections::HashMap<String, storage::CardPresentation>> {
    let ids = items
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(Default::default());
    }
    let ids = json!(ids).to_string();
    let metadata = storage::decorate_cards(ids, p.user.id.clone(), &state.db).await?;
    for item in items {
        if let Some(presentation) = item["id"].as_str().and_then(|id| metadata.get(id)) {
            if item.get("year").is_none() {
                item["year"] = json!(presentation.year);
            }
            item["watched"] = json!(presentation.watched);
            if let Some(id) = &presentation.artwork_id {
                item["artwork_url"] = json!(format!("/api/v1/catalog/{id}/artwork?grant={grant}"));
            }
        }
    }
    Ok(metadata)
}

/// A playlist's tracks from `offset` on in their manual order, as the catalog lists them.
pub(crate) async fn playlist_tracks(
    state: &AppState,
    p: &thelxinoe_core::Principal,
    playlist: String,
    offset: u32,
    limit: Option<u32>,
) -> Result<Vec<Value>> {
    let mut items = storage::playlist_tracks(&state.db, playlist, offset, limit).await?;
    let grant = crate::grants::artwork(state, p).await?;
    decorate_cards_with(state, p, &mut items.iter_mut().collect::<Vec<_>>(), &grant).await?;
    Ok(items)
}

pub async fn detail(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(media_id): Path<String>,
) -> Result<Json<Value>> {
    let p = security::require(&state, &headers, Capability::Browse).await?;
    let mut item = storage::detail(&state.db, media_id.clone())
        .await?
        .ok_or_else(ApiError::not_found)?;
    let grant = crate::grants::artwork(&state, &p).await?;
    item["artwork_url"] = Value::Null;
    decorate_cards_with(&state, &p, &mut [&mut item], &grant).await?;
    crate::managers::status::detail(&state, &p, &mut item, &grant).await?;
    if item["kind"] == "show" {
        item["ended"] = json!(crate::managers::status::ended(
            item["metadata"]["status"].as_str()
        ));
    }
    // Keep protects files from deletion, which only administrators manage.
    if p.user.role == thelxinoe_core::Role::Admin {
        item["metadata_refreshable"] = json!(
            crate::managers::can_refresh_metadata(
                &state,
                &media_id,
                item["kind"].as_str().unwrap_or_default(),
            )
            .await?
        );
        let protection = storage::keep(&state.db, media_id).await?;
        item["keep"] = json!(protection.own);
        item["kept_by"] = json!(protection.by);
        item["kept_within"] = json!(protection.within);
    }
    Ok(Json(item))
}
/// A library folder is rescanned once its changes pause this long, so a burst becomes one scan. A
/// file still being written is skipped by that scan and its next write triggers another.
const QUIET: std::time::Duration = std::time::Duration::from_secs(5);
/// Continuous activity is still scanned at least this often.
const BUSY: std::time::Duration = std::time::Duration::from_secs(600);
/// Full rescans catch anything missed: rarely while live updates work, more often without.
const WATCHED: std::time::Duration = std::time::Duration::from_secs(3600);
const UNWATCHED: std::time::Duration = std::time::Duration::from_secs(900);
/// The first and latest change seen for each library folder since it was last scanned.
type Activity = std::sync::Arc<
    std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, std::time::Instant)>>,
>;
struct Watch {
    path: String,
    watcher: Option<notify::RecommendedWatcher>,
    attempted: std::time::Instant,
}
pub async fn reconcile(state: AppState) -> anyhow::Result<()> {
    let activity = Activity::default();
    // One watcher per library folder, never the whole media mount: downloads and other
    // folders don't trigger scans or spend the system's file-watch budget.
    let mut watches = std::collections::HashMap::<String, Watch>::new();
    let mut scanned = std::collections::HashMap::<String, std::time::Instant>::new();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
    // Startup catches up on every library folder; one added later is scanned by whoever
    // added it.
    let mut started = false;
    loop {
        tick.tick().await;
        let roots = thelxinoe_catalog::roots(&state.db).await?;
        watches.retain(|id, w| roots.iter().any(|r| &r.id == id && r.path == w.path));
        scanned.retain(|id, _| roots.iter().any(|r| &r.id == id));
        for root in &roots {
            let entry = watches.entry(root.id.clone()).or_insert_with(|| Watch {
                path: root.path.clone(),
                watcher: watch(&root.id, &root.path, &activity),
                attempted: std::time::Instant::now(),
            });
            if entry.watcher.is_none() && entry.attempted.elapsed() >= UNWATCHED {
                entry.watcher = watch(&root.id, &root.path, &activity);
                entry.attempted = std::time::Instant::now();
            }
            let live = entry.watcher.is_some();
            if let Ok(mut watching) = state.library_watch.lock() {
                watching.insert(root.id.clone(), live);
            }
            let changed = activity
                .lock()
                .ok()
                .and_then(|activity| activity.get(&root.id).copied());
            if started {
                scanned
                    .entry(root.id.clone())
                    .or_insert_with(std::time::Instant::now);
            }
            let last = scanned.get(&root.id).copied();
            if due(changed, last, live, std::time::Instant::now()) {
                if let Ok(mut activity) = activity.lock() {
                    activity.remove(&root.id);
                }
                scanned.insert(root.id.clone(), std::time::Instant::now());
                enqueue_scan(&state, &root.id).await?;
            }
        }
        if let Ok(mut watching) = state.library_watch.lock() {
            watching.retain(|id, _| roots.iter().any(|r| &r.id == id));
        }
        started = true;
    }
}
/// A library folder needs a scan once its changes settle, or when its periodic rescan is due.
fn due(
    changed: Option<(std::time::Instant, std::time::Instant)>,
    scanned: Option<std::time::Instant>,
    live: bool,
    now: std::time::Instant,
) -> bool {
    let settled = changed.is_some_and(|(first, last)| {
        now.duration_since(last) >= QUIET || now.duration_since(first) >= BUSY
    });
    let refresh = if live { WATCHED } else { UNWATCHED };
    settled || scanned.is_none_or(|at| now.duration_since(at) >= refresh)
}
fn watch(id: &str, path: &str, activity: &Activity) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let (key, sink) = (id.to_owned(), activity.clone());
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| {
            matches!(
                event.kind,
                notify::EventKind::Create(_)
                    | notify::EventKind::Modify(_)
                    | notify::EventKind::Remove(_)
                    | notify::EventKind::Any
            ) && (event.paths.is_empty()
                || !event
                    .paths
                    .iter()
                    .all(|path| thelxinoe_catalog::kept_by_server(path)))
        }) && let Ok(mut activity) = sink.lock()
        {
            let now = std::time::Instant::now();
            activity
                .entry(key.clone())
                .and_modify(|changed| changed.1 = now)
                .or_insert((now, now));
        }
    })
    .ok()?;
    match watcher.watch(std::path::Path::new(path), notify::RecursiveMode::Recursive) {
        Ok(()) => Some(watcher),
        Err(error) => {
            // Dropping the watcher releases every watch added before the failure, so the
            // system's budget stays available to media servers running as the same user.
            tracing::warn!(%error, root = id, "Live library updates unavailable; rescanning every 15 minutes");
            None
        }
    }
}

#[cfg(test)]
mod watch_tests {
    use super::*;
    use std::time::{Duration, Instant};
    #[test]
    fn roots_scan_after_changes_settle_or_their_refresh_is_due() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        // Changes wait for quiet, but continuous activity is still scanned.
        assert!(!due(Some((at(0), at(20))), Some(at(0)), true, at(24)));
        assert!(due(Some((at(0), at(20))), Some(at(0)), true, at(25)));
        assert!(due(Some((at(0), at(599))), Some(at(0)), true, at(600)));
        // Without changes: never scanned, or the refresh for the watch state is due.
        assert!(due(None, None, true, at(0)));
        assert!(!due(None, Some(at(0)), true, at(900)));
        assert!(due(None, Some(at(0)), false, at(900)));
        assert!(due(None, Some(at(0)), true, at(3600)));
    }
    #[test]
    fn a_root_watch_records_changes_and_an_unwatchable_root_holds_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let activity = Activity::default();
        let path = directory.path().to_string_lossy().into_owned();
        let watcher = watch("root", &path, &activity).expect("watchable root");
        std::fs::create_dir(directory.path().join("Movie (2024)")).unwrap();
        std::fs::write(directory.path().join("Movie (2024)/movie.mkv"), b"media").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !activity.lock().unwrap().contains_key("root") {
            assert!(Instant::now() < deadline, "no change was recorded");
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(watcher);
        let missing = directory
            .path()
            .join("missing")
            .to_string_lossy()
            .into_owned();
        assert!(watch("missing", &missing, &activity).is_none());
    }
}

#[cfg(test)]
mod presentation_tests {
    use crate::test_support::{call, fixture};
    use serde_json::Value;
    #[tokio::test]
    async fn cards_expose_only_the_viewers_watched_state_and_completed_tv_containers() {
        let (_temp, state, alice) = fixture().await;
        state.db.write("test.fixture", |db| {
            db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Library','shows','/media/shows')",[])?;
            for (id,kind,parent) in [("movie","movie",None),("show","show",None),("season","season",Some("show")),("empty","season",Some("show")),("episode1","episode",Some("season")),("episode2","episode",Some("season"))] {
                db.execute("INSERT INTO media(id,root_id,kind,parent_id,evidence_key,title,created_at) VALUES (?1,'root',?2,?3,?1,?1,1)",rusqlite::params![id,kind,parent])?;
            }
            for media in ["movie", "episode1", "episode2"] {
                db.execute("INSERT INTO media_state(user_id,media_id,watched,updated_at,favorite) VALUES ('alice',?1,1,1,1)",[media])?;
            }
            Ok(())
        }).await.unwrap();
        let cards = call(&state, "/api/v1/catalog", "GET", Value::Null, &alice).await;
        assert_eq!(cards.0, axum::http::StatusCode::OK);
        for item in cards.2["items"].as_array().unwrap() {
            assert_eq!(item["watched"], item["id"] != "empty", "{item}");
        }
        let home = call(&state, "/api/v1/me/home", "GET", Value::Null, &alice).await;
        assert!(
            home.2["favorites"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["watched"] == true)
        );
        let bob =
            crate::test_support::issue_session(&state.db, "bob".into(), "web".into(), "Bob".into())
                .await
                .unwrap();
        let bob_cards = call(
            &state,
            "/api/v1/catalog",
            "GET",
            Value::Null,
            &format!("thelxinoe_session={bob}"),
        )
        .await;
        assert!(
            bob_cards.2["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["watched"] == false)
        );
        let changed = call(
            &state,
            "/api/v1/catalog/episode2/state",
            "PUT",
            serde_json::json!({"watched":false}),
            &alice,
        )
        .await;
        assert_eq!(changed.0, axum::http::StatusCode::OK);
        for kind in ["show", "season"] {
            let cards = call(
                &state,
                &format!("/api/v1/catalog?kind={kind}"),
                "GET",
                Value::Null,
                &alice,
            )
            .await;
            assert!(
                cards.2["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|item| item["watched"] == false)
            );
        }
    }

    // Music lists carry what their pages show: a track's length and format with its
    // album and artist, an album's track count and length, an artist's album and track
    // counts. `ancestor` lists everything under an artist, album by album.
    #[tokio::test]
    async fn music_lists_carry_lengths_counts_and_names() {
        let (_temp, state, alice) = fixture().await;
        state.db.write("test.fixture", |db| {
            db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Music','music','/media/music')",[])?;
            for (id, kind, parent, sort, created) in [
                ("artist", "artist", None, None, 1),
                ("album", "album", Some("artist"), None, 2),
                ("single", "album", Some("artist"), None, 3),
                ("t1", "track", Some("album"), Some(10001), 4),
                ("t2", "track", Some("album"), Some(10002), 5),
                ("t3", "track", Some("single"), Some(10001), 6),
            ] {
                db.execute("INSERT INTO media(id,root_id,kind,parent_id,evidence_key,title,sort_number,created_at) VALUES (?1,'root',?2,?3,?1,?1,?4,?5)",rusqlite::params![id,kind,parent,sort,created])?;
            }
            db.execute(r#"UPDATE media SET metadata='{"overview":"Biography"}' WHERE id='artist'"#, [])?;
            // A second edition of t1 counts once in the totals, as its row does.
            for (file, media, duration) in [("f1", "t1", "200.5"), ("f1b", "t1", "300"), ("f2", "t2", "100"), ("f3", "t3", "60")] {
                let probe = serde_json::json!({"format":{"duration":duration},"streams":[{"codec_type":"audio","codec_name":"flac","sample_rate":"44100","bits_per_raw_sample":"16"}]}).to_string();
                db.execute("INSERT INTO media_files(id,root_id,path,generation,size,modified,fingerprint,probe,scanned_at) VALUES (?1,'root',?1,'g',1,'m',?1,?2,1)",rusqlite::params![file,probe])?;
                db.execute("INSERT INTO media_sources(media_id,file_id) VALUES (?1,?2)",rusqlite::params![media,file])?;
            }
            Ok(())
        }).await.unwrap();
        let list = |path: &'static str| call(&state, path, "GET", Value::Null, &alice);
        let artist = list("/api/v1/catalog?kind=artist").await.2["items"][0].clone();
        assert_eq!(artist["album_count"], 2);
        assert_eq!(artist["track_count"], 3);
        assert_eq!(artist["duration"], 360.5);
        assert_eq!(artist["overview"], "Biography");
        let brief = list("/api/v1/catalog?kind=artist&brief=true").await.2["items"][0].clone();
        assert_eq!(brief["track_count"], 3);
        assert_eq!(brief["overview"], Value::Null);
        assert_eq!(brief["metadata"], serde_json::json!({}));
        let albums = list("/api/v1/catalog?parent=artist&sort=added&order=desc")
            .await
            .2;
        assert_eq!(albums["items"][0]["id"], "single");
        assert_eq!(albums["items"][1]["track_count"], 2);
        assert_eq!(albums["items"][1]["duration"], 300.5);
        assert_eq!(albums["items"][1]["artist"], "artist");
        let tracks = list("/api/v1/catalog?ancestor=artist&kind=track").await.2;
        assert_eq!(tracks["total"], 3);
        let ids = tracks["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|track| track["id"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["t1", "t2", "t3"]);
        let track = &tracks["items"][0];
        assert_eq!(track["duration"], 200.5);
        assert_eq!(
            track["audio"],
            serde_json::json!({"codec":"flac","sample_rate":44100,"bit_depth":16})
        );
        assert_eq!(track["album"], "album");
        assert_eq!(track["artist"], "artist");
        assert_eq!(track["artist_id"], "artist");
    }

    #[tokio::test]
    async fn watch_later_accepts_seasons_and_clears_once_everything_is_watched() {
        let (_temp, state, alice) = fixture().await;
        state.db.write("test.fixture", |db| {
            db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Library','shows','/media/shows')",[])?;
            for (id,kind,parent) in [("movie","movie",None),("show","show",None),("a","season",Some("show")),("b","season",Some("show")),("a1","episode",Some("a")),("a2","episode",Some("a")),("b1","episode",Some("b"))] {
                db.execute("INSERT INTO media(id,root_id,kind,parent_id,evidence_key,title,created_at) VALUES (?1,'root',?2,?3,?1,?1,1)",rusqlite::params![id,kind,parent])?;
            }
            // Specials never keep the whole show in Watch Later.
            db.execute("INSERT INTO media(id,root_id,kind,parent_id,evidence_key,title,sort_number,created_at) VALUES ('sp','root','season','show','sp','Specials',0,1),('sp1','root','episode','sp','sp1','sp1',1,1)",[])?;
            // Another user's list is never touched by Alice watching.
            db.execute("INSERT INTO media_state(user_id,media_id,updated_at,watch_later) VALUES ('bob','show',1,1),('bob','a',1,1)",[])?;
            Ok(())
        }).await.unwrap();
        let set = |media: &'static str, body: serde_json::Value| {
            let (state, alice) = (state.clone(), alice.clone());
            async move {
                let response = call(
                    &state,
                    &format!("/api/v1/catalog/{media}/state"),
                    "PUT",
                    body,
                    &alice,
                )
                .await;
                assert_eq!(response.0, axum::http::StatusCode::OK, "{media}");
                response.2
            }
        };
        let later = |user: &'static str, media: &'static str| {
            let state = state.clone();
            async move {
                state.db.read("test.later", move |db| Ok(db.query_row("SELECT COALESCE((SELECT watch_later FROM media_state WHERE user_id=?1 AND media_id=?2),0)",[user,media],|r| r.get::<_,bool>(0))?)).await.unwrap()
            }
        };
        for media in ["movie", "show", "a", "b", "a1"] {
            assert_eq!(
                set(media, serde_json::json!({"watch_later":true})).await["watch_later"],
                true
            );
        }
        assert_eq!(
            set("movie", serde_json::json!({"watched":true})).await["watch_later"],
            false
        );
        // A watched title can be queued again to rewatch; only becoming watched clears it.
        assert_eq!(
            set("movie", serde_json::json!({"watch_later":true})).await["watch_later"],
            true
        );
        assert_eq!(
            set("movie", serde_json::json!({"favorite":true})).await["watch_later"],
            true
        );
        set("a1", serde_json::json!({"watched":true})).await;
        assert!(!later("alice", "a1").await);
        assert!(later("alice", "a").await, "a2 is still unwatched");
        set("a2", serde_json::json!({"watched":true})).await;
        assert!(!later("alice", "a").await);
        assert!(later("alice", "show").await, "b1 is still unwatched");
        assert!(later("alice", "b").await);
        // Playback and Jellyfin clients write watched rows directly.
        state
            .db
            .write("test.watched", |db| {
                db.execute("INSERT INTO media_state(user_id,media_id,watched,updated_at) VALUES ('alice','b1',1,2)",[])?;
                Ok(())
            })
            .await
            .unwrap();
        assert!(!later("alice", "b").await);
        assert!(!later("alice", "show").await);
        assert!(later("bob", "show").await);
        assert!(later("bob", "a").await);
    }

    #[tokio::test]
    async fn home_inherits_show_artwork_without_exposing_other_users_shelves() {
        let (_temp, state, alice) = fixture().await;
        state.db.write("test.fixture", |db| {
            db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Shows','shows','/media/shows')",[])?;
            for (id,kind,parent,metadata) in [("show","show",None,"{\"artwork_cached\":true}"),("season","season",Some("show"),"{}"),("episode","episode",Some("season"),"{}")] {
                db.execute("INSERT INTO media(id,root_id,kind,parent_id,evidence_key,title,metadata,created_at) VALUES (?1,'root',?2,?3,?1,?1,?4,1)",rusqlite::params![id,kind,parent,metadata])?;
            }
            db.execute("INSERT INTO media_state(user_id,media_id,watched,updated_at,favorite) VALUES ('alice','episode',0,1,1)",[])?;
            Ok(())
        }).await.unwrap();
        let response = call(&state, "/api/v1/me/home", "GET", Value::Null, &alice).await;
        assert_eq!(response.0, axum::http::StatusCode::OK);
        let url = response.2["favorites"][0]["artwork_url"].as_str().unwrap();
        assert!(url.starts_with("/api/v1/catalog/show/artwork?grant="));
        let bob =
            crate::test_support::issue_session(&state.db, "bob".into(), "web".into(), "Bob".into())
                .await
                .unwrap();
        assert_eq!(
            call(
                &state,
                "/api/v1/me/home",
                "GET",
                Value::Null,
                &format!("thelxinoe_session={bob}")
            )
            .await
            .2["favorites"],
            serde_json::json!([])
        );
    }
}

#[cfg(test)]
mod root_tests {
    use crate::{
        AppState,
        test_support::{call, fixture},
    };
    use axum::http::StatusCode;
    use serde_json::{Value, json};

    async fn rows(state: &AppState, sql: &'static str) -> Vec<String> {
        state
            .db
            .read("test.rows", move |db| {
                Ok(db
                    .prepare(sql)?
                    .query_map([], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?)
            })
            .await
            .unwrap()
    }

    // Only administrators manage library folders. Removing one takes its media items, and
    // everyone's state for them, out of the catalog and retires its queued work, while its
    // files, playback history and other library folders stay.
    #[tokio::test]
    async fn administrators_add_rename_and_remove_library_folders() {
        let (_temp, state, alice) = fixture().await;
        let bob =
            crate::test_support::issue_session(&state.db, "bob".into(), "web".into(), "Bob".into())
                .await
                .unwrap();
        let bob = format!("thelxinoe_session={bob}");
        state
            .db
            .write("test.fixture", |db| {
                db.execute("UPDATE users SET role='admin' WHERE id='alice'", [])?;
                Ok(())
            })
            .await
            .unwrap();
        for folder in ["movies", "shows"] {
            std::fs::create_dir_all(state.config.media.join(folder)).unwrap();
        }
        let film = state.config.media.join("movies/Film (2020).mkv");
        std::fs::write(&film, b"media").unwrap();
        let folder = |name: &str, kind: &str| json!({"name":name,"kind":kind,"path":state.config.media.join(kind)});
        let roots = "/api/v1/catalog/roots";
        assert_eq!(
            call(&state, roots, "POST", folder("Movies", "movies"), &bob)
                .await
                .0,
            StatusCode::FORBIDDEN
        );
        let movies = call(&state, roots, "POST", folder("Movies", "movies"), &alice).await;
        assert_eq!(movies.0, StatusCode::OK);
        let movies = movies.2["id"].as_str().unwrap().to_owned();
        let shows = call(&state, roots, "POST", folder("Shows", "shows"), &alice).await;
        let shows = shows.2["id"].as_str().unwrap().to_owned();

        let path = format!("{roots}/{movies}");
        for (name, cookie, status) in [
            ("Films", &bob, StatusCode::FORBIDDEN),
            (" ", &alice, StatusCode::BAD_REQUEST),
            ("Films", &alice, StatusCode::OK),
        ] {
            let renamed = call(&state, &path, "PATCH", json!({"name":name}), cookie).await;
            assert_eq!(renamed.0, status, "{name}");
        }
        assert_eq!(
            call(
                &state,
                &format!("{roots}/unknown"),
                "PATCH",
                json!({"name":"Films"}),
                &alice
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        let listed = call(&state, roots, "GET", Value::Null, &alice).await.2;
        let names = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|root| root["name"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(names, ["Films", "Shows"]);

        let (m, s) = (movies.clone(), shows.clone());
        state.db.write("test.fixture", move |db| {
            for (root, media, file) in [(&m, "film", "film-file"), (&s, "show", "show-file")] {
                db.execute("INSERT INTO media(id,root_id,kind,evidence_key,title,created_at) VALUES (?1,?2,'movie',?1,?1,1)", rusqlite::params![media, root])?;
                db.execute("INSERT INTO media_files(id,root_id,path,generation,size,modified,fingerprint,probe,scanned_at) VALUES (?1,?2,?1,'g',1,'1','f','{}',1)", rusqlite::params![file, root])?;
                db.execute("INSERT INTO media_sources VALUES (?1,?2)", [media, file])?;
                db.execute("INSERT INTO media_state(user_id,media_id,watched,updated_at) VALUES ('alice',?1,1,1)", [media])?;
            }
            // Rows that refer to the media items and files without cascading.
            db.execute("INSERT INTO media_files(id,root_id,path,generation,size,modified,fingerprint,probe,scanned_at) VALUES ('trailer',?1,'trailer','g',1,'1','t','{}',1)", [&m])?;
            db.execute("INSERT INTO local_trailers VALUES ('film','trailer')", [])?;
            db.execute("INSERT INTO media_operations(id,media_id,action,state,targets,created_at,updated_at) VALUES ('operation','film','delete','complete','[]',1,1)", [])?;
            db.execute("INSERT INTO retention_candidates(id,media_id,operation_id,stamp,state,eligible_at,due_at) VALUES ('candidate','film','operation','stamp','pending',1,1)", [])?;
            db.execute("INSERT INTO manager_services(id,name,kind,container_id,port,generation,credential,media_source,version,checked_at) VALUES ('radarr','Radarr','radarr','radarr',7878,'g',x'00','/media','5',1)", [])?;
            db.execute("INSERT INTO manager_bindings(file_id,service_id,generation,service_generation,manager_file_id,entity_id,manager_path,external_id,members,checked_at) VALUES ('film-file','radarr','g','g',1,1,'/movies/Film.mkv','1','[]',1)", [])?;
            db.execute("INSERT INTO jobs(id,kind,subject,payload,state,available_at,created_at) VALUES ('refresh','metadata.refresh','film','{}','queued',1,1)", [])?;
            db.execute("INSERT INTO playback_history(playback_id,user_id,platform,media_id,media_title,content_type,device_name,started_at,updated_at,position,state) VALUES ('p','alice','movies','film','Film','movie','Browser',1,1,1,'stopped')", [])?;
            Ok(())
        }).await.unwrap();

        assert_eq!(
            call(&state, &path, "DELETE", Value::Null, &bob).await.0,
            StatusCode::FORBIDDEN
        );
        // Like deleting a user, it forgets everyone's progress, so it needs a recent sign-in.
        let verified = |at: i64| {
            state.db.write("test.verified", move |db| {
                db.execute(
                    "UPDATE sessions SET verified_at=?1 WHERE user_id='alice'",
                    [at],
                )?;
                Ok(())
            })
        };
        verified(thelxinoe_core::now() - 301).await.unwrap();
        let (status, _, body) = call(&state, &path, "DELETE", Value::Null, &alice).await;
        assert_eq!(
            (status, body["error"]["code"].as_str()),
            (StatusCode::FORBIDDEN, Some("verification_required"))
        );
        verified(thelxinoe_core::now()).await.unwrap();
        assert_eq!(
            call(&state, &path, "DELETE", Value::Null, &alice).await.0,
            StatusCode::OK
        );
        assert_eq!(
            call(&state, &path, "DELETE", Value::Null, &alice).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            rows(&state, "SELECT name FROM library_roots").await,
            ["Shows"]
        );
        assert_eq!(rows(&state, "SELECT id FROM media").await, ["show"]);
        assert_eq!(
            rows(&state, "SELECT id FROM media_files").await,
            ["show-file"]
        );
        assert_eq!(
            rows(&state, "SELECT media_id FROM media_state").await,
            ["show"]
        );
        assert_eq!(
            rows(&state, "SELECT media_title FROM playback_history").await,
            ["Film"]
        );
        assert!(film.exists(), "files on disk stay");
        // The new folder's scan and the media item's refresh are done; the other folder's
        // scan still waits.
        let s = shows.clone();
        let jobs = state
            .db
            .read("test.jobs", move |db| {
                Ok(db
                    .prepare("SELECT subject,state FROM jobs ORDER BY subject=?1,kind")?
                    .query_map([&s], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap();
        assert_eq!(
            jobs,
            [
                (movies, "complete".to_owned()),
                ("film".to_owned(), "complete".to_owned()),
                (shows, "queued".to_owned()),
            ]
        );
        assert_eq!(
            rows(
                &state,
                "SELECT action FROM audit WHERE action LIKE 'library.%' ORDER BY id"
            )
            .await,
            [
                "library.add",
                "library.add",
                "library.rename",
                "library.remove"
            ]
        );
        assert!(
            state
                .db
                .read("test.foreign_keys", |db| Ok(!db
                    .prepare("PRAGMA foreign_key_check")?
                    .exists([])?))
                .await
                .unwrap()
        );
    }

    fn wav() -> Vec<u8> {
        let samples = vec![0u8; 16000];
        let mut out = b"RIFF".to_vec();
        out.extend((36 + samples.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend([1, 0, 1, 0]);
        out.extend(8000u32.to_le_bytes());
        out.extend(16000u32.to_le_bytes());
        out.extend([2, 0, 16, 0]);
        out.extend(b"data");
        out.extend((samples.len() as u32).to_le_bytes());
        out.extend(samples);
        out
    }

    // A library folder removed while its scan was probing: the scan writes nothing and its job
    // completes rather than failing.
    #[tokio::test]
    async fn a_scan_of_a_library_removed_while_it_ran_completes_without_writing() {
        let (_temp, state, _) = fixture().await;
        crate::test_support::tool_runtime::install(
            &state.tools.runtime,
            &state.config.state.join("tools"),
        );
        let folder = state.config.media.join("music");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Song.wav"), wav()).unwrap();
        let path = folder.to_string_lossy().into_owned();
        state.db.write("test.fixture", move |db| {
            db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Music','music',?1)", [path])?;
            db.execute("INSERT INTO jobs(id,kind,subject,payload,state,available_at,created_at) VALUES ('scan','library.scan','root','{\"root_id\":\"root\"}','queued',1,1)", [])?;
            Ok(())
        }).await.unwrap();
        let queue = thelxinoe_jobs::Queue(state.db.clone());
        let job = queue.claim_general().await.unwrap().unwrap();
        // The scan probes the folder, then waits for the media lease to write.
        let lease = state.media_operations.write().await;
        let scan = tokio::spawn({
            let state = state.clone();
            async move { crate::run_job(state, job).await }
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !state.db.read("test.probed", |db| Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM events WHERE kind='catalog.scan.progress' AND json_extract(payload,'$.completed')=1)", [], |r| r.get::<_, bool>(0))?)).await.unwrap() {
            assert!(std::time::Instant::now() < deadline, "the scan never probed");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let admin = thelxinoe_core::Principal {
            user: thelxinoe_core::User {
                id: "alice".into(),
                username: "alice".into(),
                role: thelxinoe_core::Role::Admin,
                timezone: "UTC".into(),
            },
            session_id: "session".into(),
            transport: "web".into(),
        };
        assert!(
            super::storage::remove_root(&state.db, admin, "root".into())
                .await
                .unwrap()
        );
        drop(lease);
        scan.await.unwrap();
        assert_eq!(
            rows(
                &state,
                "SELECT state||':'||COALESCE(error,'') FROM jobs WHERE id='scan'"
            )
            .await,
            ["complete:"]
        );
        assert!(rows(&state, "SELECT id FROM media_files").await.is_empty());
    }
}
