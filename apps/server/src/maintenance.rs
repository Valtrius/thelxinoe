//! Daily housekeeping: finished jobs, expired sign-in credentials, old tool runs, stale
//! segment fingerprints, files missing for a month and cached artwork, subtitles and
//! trickplay. Unused Docker images go after each maintenance window.

#[path = "storage/maintenance.rs"]
mod storage;

use crate::AppState;
use chrono::NaiveDate;
use serde_json::json;
use std::time::Duration;
use thelxinoe_core::now;

/// Prunes once a day, starting a few minutes after startup so it never competes with it.
pub async fn run(state: AppState) -> anyhow::Result<()> {
    tokio::time::sleep(Duration::from_secs(300)).await;
    loop {
        prune(&state).await?;
        tokio::time::sleep(Duration::from_secs(86400)).await;
    }
}

async fn prune(state: &AppState) -> anyhow::Result<()> {
    if let Err(error) = crate::artwork::prune(&state.config.cache).await {
        tracing::warn!(%error, "Card artwork cache cleanup failed");
    }
    if let Err(error) = crate::subtitles::prune(state).await {
        tracing::warn!("Subtitle cache cleanup failed: {error:#}");
    }
    if let Err(error) = crate::trickplay::prune(state).await {
        tracing::warn!("Trickplay cache cleanup failed: {error:#}");
    }
    let started = now();
    let mut removed = 0;
    loop {
        let batch = storage::prune(&state.db, started).await?;
        if batch == 0 {
            break;
        }
        removed += batch;
        tokio::task::yield_now().await;
    }
    if removed > 0 {
        tracing::info!(
            removed,
            "Pruned finished jobs, expired sign-in credentials, old tool runs, stale fingerprints and missing files"
        );
    }
    Ok(())
}

/// Asks the controller to remove unused images once a maintenance window has ended, so
/// the updates it ran have left their old images behind. A window open all day ends when
/// the next one opens.
pub async fn collect_images(state: AppState) -> anyhow::Result<()> {
    let mut watched = None;
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        watched = collect_after_window(&state, watched).await?;
    }
}

/// The window occurrence still waiting for its cleanup after this attempt.
async fn collect_after_window(
    state: &AppState,
    watched: Option<NaiveDate>,
) -> anyhow::Result<Option<NaiveDate>> {
    let policy = crate::product::configured_policy(state)
        .await
        .map_err(|e| anyhow::anyhow!("{}", e.2))?;
    let open = crate::timezones::opened_server_window(
        state,
        policy.window_start.into(),
        policy.window_end.into(),
    )
    .await?;
    let mut pending = watched.filter(|watched| open != Some(*watched));
    if pending.is_some() && !crate::product::validating(state) {
        match crate::managers::controller_request(state, "/images/collect", Some(json!({}))).await {
            Ok(_) => pending = None,
            // An update or backup still running, or a controller restarting: try again.
            Err(e)
                if e.1 == "dependency_unavailable"
                    || e.2.contains("Another Docker operation is active") => {}
            Err(e) => {
                tracing::warn!(error = e.2, "Unused Docker image cleanup failed");
                pending = None;
            }
        }
    }
    Ok(open.or(pending))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::fixture;

    async fn window(state: &AppState, start: u32, end: u32) {
        let policy = json!({"policy":"automatic","window_start":start,"window_end":end});
        state
            .db
            .write("test.policy", move |db| {
                db.execute(
                    "INSERT INTO settings(key,value) VALUES ('product.policy',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [policy.to_string()],
                )?;
                db.execute(
                    "INSERT INTO settings(key,value) VALUES ('timezone','UTC') ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn images_are_collected_once_after_a_window_ends_and_retried_while_busy() {
        let (_temp, state, _cookie) = fixture().await;
        // Closed now.
        let hour = chrono::Timelike::hour(&chrono::Utc::now());
        window(&state, (hour + 2) % 24, (hour + 3) % 24).await;
        let ended = NaiveDate::from_ymd_opt(2026, 12, 18);
        let posted = |state: &AppState| {
            state
                .managers
                .docker
                .lock()
                .unwrap()
                .remove("posted/stack/images/collect")
                .is_some()
        };
        // Nothing to clean up before a window was seen open.
        assert_eq!(collect_after_window(&state, None).await.unwrap(), None);
        assert!(!posted(&state));
        state.managers.docker.lock().unwrap().insert(
            "stack/images/collect".into(),
            json!({"__error":["conflict","Another Docker operation is active"]}),
        );
        assert_eq!(collect_after_window(&state, ended).await.unwrap(), ended);
        assert!(posted(&state));
        state.managers.docker.lock().unwrap().insert(
            "stack/images/collect".into(),
            json!({"removed":2,"bytes":10}),
        );
        assert_eq!(collect_after_window(&state, ended).await.unwrap(), None);
        assert!(posted(&state));
    }

    #[tokio::test]
    async fn an_open_window_waits_and_one_open_all_day_ends_when_the_next_opens() {
        let (_temp, state, _cookie) = fixture().await;
        state.managers.docker.lock().unwrap().insert(
            "stack/images/collect".into(),
            json!({"removed":0,"bytes":0}),
        );
        // An equal start and end keeps the window open all day.
        window(&state, 4, 4).await;
        let open = collect_after_window(&state, None).await.unwrap();
        assert!(open.is_some());
        assert_eq!(collect_after_window(&state, open).await.unwrap(), open);
        assert!(
            !state
                .managers
                .docker
                .lock()
                .unwrap()
                .contains_key("posted/stack/images/collect")
        );
        let yesterday = open.and_then(|date| date.pred_opt());
        assert_eq!(collect_after_window(&state, yesterday).await.unwrap(), open);
        assert!(
            state
                .managers
                .docker
                .lock()
                .unwrap()
                .contains_key("posted/stack/images/collect")
        );
    }

    #[tokio::test]
    async fn pruning_keeps_recent_unfinished_and_latest_rows() {
        let (_temp, state, _cookie) = fixture().await;
        let old = now() - 8 * 86400;
        state
            .db
            .write("test.fixture", move |db| {
                let job = |id: &str, state: &str, completed: Option<i64>| {
                    db.execute(
                        "INSERT INTO jobs(id,kind,subject,payload,state,available_at,completed_at,created_at) VALUES (?1,'library.scan','root','{}',?2,?3,?4,?3)",
                        rusqlite::params![id, state, old, completed],
                    )
                };
                job("old-complete", "complete", Some(old))?;
                job("old-failed", "failed", Some(old))?;
                job("retired", "complete", None)?;
                job("recent-failed", "failed", Some(now()))?;
                job("waiting", "queued", None)?;
                for (id, expires) in [("expired", old), ("current", now() + 3600)] {
                    db.execute(
                        "INSERT INTO sessions(id,user_id,token_hash,transport,name,created_at,expires_at,last_seen) VALUES (?1,'alice',?1,'web','Browser',?2,?3,?2)",
                        rusqlite::params![id, old, expires],
                    )?;
                }
                let year = 365 * 86400;
                for (id, created, seen) in [("idle", old, now() - year / 3), ("capped", now() - 2 * year, now()), ("in-use", old, now())] {
                    db.execute(
                        "INSERT INTO auth_remembered_devices(id,user_id,token_hash,name,created_at,last_seen) VALUES (?1,'alice',?1,'Browser',?2,?3)",
                        rusqlite::params![id, created, seen],
                    )?;
                }
                for (hash, expires) in [("lapsed", now() - 1), ("known", now() + 3600)] {
                    db.execute(
                        "INSERT INTO auth_known_browsers(token_hash,user_id,expires_at) VALUES (?1,'alice',?2)",
                        rusqlite::params![hash, expires],
                    )?;
                }
                db.execute("INSERT INTO server_tools(id,channel) VALUES ('ffmpeg','stable') ON CONFLICT DO NOTHING", [])?;
                for (id, stage) in [("check-1", "complete"), ("check-2", "failed"), ("check-3", "complete")] {
                    db.execute(
                        "INSERT INTO tool_jobs(id,tool,action,manual,revision,stage,created_at,updated_at) VALUES (?1,'ffmpeg','check',0,0,?2,?3,?3)",
                        rusqlite::params![id, stage, old],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        prune(&state).await.unwrap();
        assert_eq!(
            rows(&state, "SELECT id FROM jobs ORDER BY id").await,
            ["recent-failed", "waiting"]
        );
        let sessions = rows(&state, "SELECT id FROM sessions").await;
        assert!(
            sessions.contains(&"current".to_owned()) && !sessions.contains(&"expired".to_owned())
        );
        assert_eq!(
            rows(&state, "SELECT id FROM auth_remembered_devices").await,
            ["in-use"]
        );
        assert_eq!(
            rows(&state, "SELECT token_hash FROM auth_known_browsers").await,
            ["known"]
        );
        assert_eq!(
            rows(&state, "SELECT id FROM tool_jobs WHERE tool='ffmpeg'").await,
            ["check-3"]
        );
    }

    #[tokio::test]
    async fn pruning_drops_stale_fingerprints_and_long_missing_files_but_keeps_their_media() {
        let (_temp, state, _cookie) = fixture().await;
        let old = now() - 31 * 86400;
        state
            .db
            .write("test.fixture", move |db| {
                db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Films','movies','/media')", [])?;
                db.execute(
                    "INSERT INTO sessions(id,user_id,token_hash,transport,name,created_at,expires_at,last_seen) VALUES ('auth','alice','auth','web','Browser',?1,?2,?1)",
                    rusqlite::params![old, now() + 3600],
                )?;
                for (file, generation, present, scanned) in [
                    ("current", "g2", 1, old),
                    ("gone", "g", 0, old),
                    ("recent", "g", 0, now() - 86400),
                    ("playing", "g", 0, old),
                ] {
                    db.execute("INSERT INTO media(id,root_id,kind,evidence_key,title,created_at) VALUES (?1,'root','movie',?1,?1,1)", [file])?;
                    db.execute(
                        "INSERT INTO media_files(id,root_id,path,generation,size,modified,fingerprint,probe,present,scanned_at) VALUES (?1,'root','/media/'||?1,?2,1,'1',?1,'{}',?3,?4)",
                        rusqlite::params![file, generation, present, scanned],
                    )?;
                    db.execute("INSERT INTO media_sources VALUES (?1,?1)", [file])?;
                    db.execute("INSERT INTO segment_fingerprints VALUES (?1,?2,'intro',0,'[]')", [file, generation])?;
                }
                db.execute("INSERT INTO segment_fingerprints VALUES ('current','g1','intro',0,'[]')", [])?;
                db.execute("INSERT INTO media_state(user_id,media_id,watched,updated_at) VALUES ('alice','gone',1,1)", [])?;
                db.execute(
                    "INSERT INTO playback_sessions(id,user_id,auth_session_id,media_id,file_id,generation,edition,state,mode,options,duration,created_at,updated_at) VALUES ('play','alice','auth','playing','playing','g','','stopped','direct','{}',100,1,1)",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        prune(&state).await.unwrap();
        assert_eq!(
            rows(
                &state,
                "SELECT file_id||':'||generation FROM segment_fingerprints ORDER BY 1"
            )
            .await,
            ["current:g2", "playing:g", "recent:g"]
        );
        assert_eq!(
            rows(&state, "SELECT id FROM media_files ORDER BY id").await,
            ["current", "playing", "recent"]
        );
        assert_eq!(
            rows(&state, "SELECT file_id FROM media_sources ORDER BY file_id").await,
            ["current", "playing", "recent"]
        );
        assert_eq!(
            rows(&state, "SELECT id FROM media ORDER BY id").await,
            ["current", "gone", "playing", "recent"]
        );
        assert_eq!(
            rows(&state, "SELECT media_id FROM media_state WHERE watched=1").await,
            ["gone"]
        );
    }

    async fn rows(state: &AppState, sql: &'static str) -> Vec<String> {
        state
            .db
            .read("test.rows", move |c| {
                Ok(c.prepare(sql)?
                    .query_map([], |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?)
            })
            .await
            .unwrap()
    }
}
