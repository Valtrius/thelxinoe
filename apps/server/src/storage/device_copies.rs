//! Database operations for device copies.
use super::*;
use rusqlite::{OptionalExtension, params};
use thelxinoe_database::Database;

/// Whether the user keeps the YouTube video themselves: requested or pinned.
pub(super) async fn wanted(db: &Database, user: String, video: String) -> anyhow::Result<bool> {
    db.read("device_copies.wanted", move |db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM youtube_download_requests WHERE user_id=?1 AND video_id=?2) OR EXISTS(SELECT 1 FROM youtube_state WHERE user_id=?1 AND video_id=?2 AND pinned=1)",
            params![user, video],
            |r| r.get::<_, bool>(0),
        )?)
    })
    .await
}

/// Where the download of a YouTube video stands.
pub(super) enum Download {
    Missing,
    /// Queued, under way or waiting to retry.
    Pending,
    /// Failed for good, with what users are told.
    Ended(String),
}
pub(super) async fn download(db: &Database, video: String) -> anyhow::Result<Download> {
    db.read("device_copies.download", move |db| {
        Ok(db
            .query_row(
                "SELECT state IN ('failed','unavailable','extractor_authentication_required','network_blocked') AND retry_at IS NULL,error FROM youtube_downloads WHERE video_id=?1",
                [video],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .map_or(Download::Missing, |(ended, error)| match ended {
                true => Download::Ended(
                    error.unwrap_or_else(|| "The server could not download this video".into()),
                ),
                false => Download::Pending,
            }))
    })
    .await
}

pub(super) async fn withdraw(db: &Database, user: String, video: String) -> anyhow::Result<()> {
    db.write("device_copies.withdraw", move |db| {
        db.execute(
            "DELETE FROM youtube_download_requests WHERE user_id=?1 AND video_id=?2",
            params![user, video],
        )?;
        Ok(())
    })
    .await
}

/// A playback session of a device copy.
pub(super) struct Session {
    pub(super) id: String,
    pub(super) user: String,
    pub(super) auth: String,
    /// The YouTube video the copy is, if it is one.
    pub(super) video: Option<String>,
    pub(super) copy: Copied,
    /// Where playback starts or, for playback recorded afterwards, where it ended.
    pub(super) position: Option<f64>,
    pub(super) state: &'static str,
    /// When the session started, in seconds.
    pub(super) at: i64,
}

/// The resume point of the copy's media: none once it was played to the end.
fn resume_point(tx: &rusqlite::Transaction<'_>, s: &Session) -> rusqlite::Result<f64> {
    let saved = match &s.video {
        Some(video) => tx.query_row(
            "SELECT position FROM youtube_state WHERE user_id=?1 AND video_id=?2",
            params![s.user, video],
            |r| r.get::<_, f64>(0),
        ),
        None => tx.query_row(
            "SELECT position FROM edition_progress WHERE user_id=?1 AND media_id=?2 AND edition=?3",
            params![s.user, s.copy.media_id, s.copy.edition],
            |r| r.get::<_, f64>(0),
        ),
    }
    .optional()?
    .unwrap_or(0.0);
    Ok(if crate::watching::finished(saved, s.copy.duration) {
        0.0
    } else {
        saved.clamp(0.0, s.copy.duration)
    })
}

/// Inserts the session; false when its media is gone or the session already exists.
fn insert(tx: &rusqlite::Transaction<'_>, s: &Session, position: f64) -> rusqlite::Result<bool> {
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM playback_sessions WHERE id=?1)",
        [&s.id],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    match &s.video {
        Some(video) => {
            tx.execute(
                "INSERT INTO youtube_media(video_id) VALUES (?1) ON CONFLICT DO NOTHING",
                [video],
            )?;
        }
        None => {
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM media_sources WHERE media_id=?1 AND file_id=?2)",
                params![s.copy.media_id, s.copy.file_id],
                |r| r.get::<_, bool>(0),
            )? {
                return Ok(false);
            }
        }
    }
    let library = s.video.is_none();
    tx.execute(
        "INSERT INTO playback_sessions(id,user_id,auth_session_id,media_id,file_id,generation,edition,state,mode,options,duration,position,created_at,updated_at,youtube_video_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,'direct','{}',?9,?10,?11,?11,?12)",
        params![
            s.id,
            s.user,
            s.auth,
            library.then_some(&s.copy.media_id),
            library.then_some(&s.copy.file_id),
            s.copy.generation,
            s.copy.edition,
            s.state,
            s.copy.duration,
            position,
            s.at,
            s.video,
        ],
    )?;
    Ok(true)
}

/// Starts a session that plays on the device; returns where it starts, or nothing when its
/// media is gone.
pub(super) async fn start(db: &Database, s: Session) -> anyhow::Result<Option<f64>> {
    db.write("device_copies.start", move |db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let position = match s.position {
            Some(position) => position.clamp(0.0, s.copy.duration),
            None => resume_point(&tx, &s)?,
        };
        if !insert(&tx, &s, position)? {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(position))
    })
    .await
}

/// Records playback that ended at `ended_at`, in milliseconds, with `active_seconds` of it
/// played; false when it was recorded before or its media is gone.
pub(super) async fn record(
    db: &Database,
    s: Session,
    ended_at: i64,
    active_seconds: f64,
) -> anyhow::Result<bool> {
    db.write("device_copies.record", move |db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let position = s.position.unwrap_or(0.0);
        if !insert(&tx, &s, position)? {
            return Ok(false);
        }
        let ended = ended_at / 1000;
        tx.execute(
            "UPDATE playback_sessions SET sequence=0,updated_at=?2 WHERE id=?1",
            params![s.id, ended],
        )?;
        let seconds = crate::statistics::record_span(
            &tx,
            &s.id,
            position,
            active_seconds,
            s.at * 1000,
            ended_at,
        )?;
        let duration = s.copy.duration;
        let mut change = json!({"id":s.id,"state":"stopped","media_id":s.copy.media_id,"position":position,"duration":duration});
        // A resume point the server changed after this playback stays.
        match &s.video {
            Some(video) => {
                let changed: Option<i64> = tx
                    .query_row(
                        "SELECT updated_at FROM youtube_state WHERE user_id=?1 AND video_id=?2",
                        params![s.user, video],
                        |r| r.get(0),
                    )
                    .optional()?;
                if changed.is_none_or(|at| at <= ended) {
                    crate::online::downloads::record_state_at(
                        &tx, &s.user, video, position, duration, true, ended,
                    )?;
                }
                change["watched"] = json!(
                    tx.query_row(
                        "SELECT watched FROM youtube_state WHERE user_id=?1 AND video_id=?2",
                        params![s.user, video],
                        |r| r.get::<_, bool>(0),
                    )
                    .optional()?
                    .unwrap_or(false)
                );
            }
            None => {
                let changed: Option<i64> = tx.query_row(
                    "SELECT MAX(updated_at) FROM edition_progress WHERE user_id=?1 AND media_id=?2",
                    params![s.user, s.copy.media_id],
                    |r| r.get(0),
                )?;
                if changed.is_none_or(|at| at <= ended) {
                    crate::watching::record_playback(
                        &tx,
                        &s.user,
                        crate::watching::Played {
                            media: &s.copy.media_id,
                            edition: &s.copy.edition,
                            file: Some(&s.copy.file_id),
                            position,
                            duration,
                        },
                        ended,
                    )?;
                }
            }
        }
        crate::history::record_between(&tx, &s.id, position, "stopped", seconds, s.at, ended)?;
        crate::storage::record_event(&tx, Some(&s.user), "playback.changed", &change)?;
        tx.commit()?;
        Ok(true)
    })
    .await
}
