use super::VideoUsage;
use crate::online::downloads::Folders;
use anyhow::{Context, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{path::Path, time::UNIX_EPOCH};
use thelxinoe_core::{id, now};
use thelxinoe_database::Database;

struct Policy {
    watched: bool,
    delay: i64,
    limit: i64,
    revision: i64,
}
struct Download {
    video: String,
    generation: String,
    path: Option<String>,
    size: i64,
    modified: Option<String>,
}
struct Eligibility {
    stamp: String,
    users: Vec<String>,
    delay: i64,
}
struct Candidate {
    id: String,
    video: String,
    generation: String,
    stamp: String,
    reason: String,
    state: String,
    due: i64,
}

fn policy(db: &Connection) -> anyhow::Result<Policy> {
    Ok(db.query_row("SELECT enabled,grace_seconds,storage_limit_bytes,updated_at FROM retention_policies WHERE domain='videos'",[],|r|Ok(Policy{watched:r.get(0)?,delay:r.get(1)?,limit:r.get(2)?,revision:r.get(3)?}))?)
}

fn pinned(db: &Connection, video: &str) -> anyhow::Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM youtube_state WHERE video_id=?1 AND pinned=1)",
        [video],
        |r| r.get(0),
    )?)
}

pub(crate) fn playing(db: &Connection, video: &str) -> anyhow::Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM playback_sessions WHERE youtube_video_id=?1 AND state IN ('ready','playing','paused') AND updated_at>?2)",params![video,now()-120],|r|r.get(0))?)
}

fn download(db: &Connection, video: &str) -> anyhow::Result<Option<Download>> {
    Ok(db.query_row("SELECT video_id,generation,path,COALESCE(size,0),modified FROM youtube_downloads WHERE video_id=?1 AND state='ready'",[video],|r|Ok(Download{video:r.get(0)?,generation:r.get(1)?,path:r.get(2)?,size:r.get(3)?,modified:r.get(4)?})).optional()?)
}

fn usage(db: &Connection) -> anyhow::Result<VideoUsage> {
    // A download whose file changed can't be removed here; it doesn't hold space hostage.
    let (unpinned_bytes,pinned_bytes)=db.query_row("SELECT COALESCE(SUM(CASE WHEN EXISTS(SELECT 1 FROM youtube_state s WHERE s.video_id=d.video_id AND s.pinned=1) THEN 0 ELSE d.size END),0),COALESCE(SUM(CASE WHEN EXISTS(SELECT 1 FROM youtube_state s WHERE s.video_id=d.video_id AND s.pinned=1) THEN d.size ELSE 0 END),0) FROM youtube_downloads d WHERE d.state='ready' AND NOT EXISTS(SELECT 1 FROM video_retention_candidates c WHERE c.video_id=d.video_id AND c.generation=d.generation AND c.state='blocked')",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
    let waiting = db.query_row(
        "SELECT COUNT(*) FROM youtube_downloads WHERE state='waiting_for_space'",
        [],
        |r| r.get(0),
    )?;
    Ok(VideoUsage {
        unpinned_bytes,
        pinned_bytes,
        waiting,
    })
}

/// Space unpinned downloads hold that eviction can't free now, because they're playing.
fn held(db: &Connection) -> anyhow::Result<i64> {
    Ok(db.query_row("SELECT COALESCE(SUM(d.size),0) FROM youtube_downloads d WHERE d.state='ready' AND NOT EXISTS(SELECT 1 FROM youtube_state s WHERE s.video_id=d.video_id AND s.pinned=1) AND NOT EXISTS(SELECT 1 FROM video_retention_candidates c WHERE c.video_id=d.video_id AND c.generation=d.generation AND c.state='blocked') AND EXISTS(SELECT 1 FROM playback_sessions p WHERE p.youtube_video_id=d.video_id AND p.state IN ('ready','playing','paused') AND p.updated_at>?1)",[now()-120],|r|r.get(0))?)
}

fn eligibility(db: &Connection, d: &Download) -> anyhow::Result<Option<Eligibility>> {
    let p = policy(db)?;
    if !p.watched || pinned(db, &d.video)? || playing(db, &d.video)? {
        return Ok(None);
    }
    let audience=db.prepare("WITH interested(user_id,added_at) AS (SELECT user_id,MAX(added_at) FROM youtube_watchlist_items WHERE video_id=?1 GROUP BY user_id UNION ALL SELECT user_id,requested_at FROM youtube_download_requests WHERE video_id=?1) SELECT u.id,u.username,COALESCE(s.watched,0),COALESCE(s.watched_revision,0),MAX(i.added_at) FROM interested i JOIN users u ON u.id=i.user_id LEFT JOIN youtube_state s ON s.user_id=u.id AND s.video_id=?1 GROUP BY u.id ORDER BY u.id")?.query_map([&d.video],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,bool>(2)?,r.get::<_,i64>(3)?,r.get::<_,i64>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    if audience.iter().any(|a| !a.2) {
        return Ok(None);
    }
    let stamp = Sha256::digest(serde_json::to_vec(&(
        &d.generation,
        d.size,
        &d.modified,
        p.revision,
        &audience,
    ))?)
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect();
    Ok(Some(Eligibility {
        stamp,
        users: audience.into_iter().map(|a| a.1).collect(),
        delay: p.delay,
    }))
}

fn candidate(db: &Connection, key: &str) -> anyhow::Result<Option<Candidate>> {
    Ok(db.query_row("SELECT id,video_id,generation,stamp,reason,state,due_at FROM video_retention_candidates WHERE id=?1",[key],|r|Ok(Candidate{id:r.get(0)?,video:r.get(1)?,generation:r.get(2)?,stamp:r.get(3)?,reason:r.get(4)?,state:r.get(5)?,due:r.get(6)?})).optional()?)
}

fn insert_candidate(
    db: &Connection,
    d: &Download,
    reason: &str,
    stamp: &str,
    delay: i64,
    users: &[String],
) -> anyhow::Result<String> {
    let key = id();
    let title = db
        .query_row(
            "SELECT title FROM youtube_videos WHERE video_id=?1 ORDER BY user_id LIMIT 1",
            [&d.video],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .unwrap_or_else(|| d.video.clone());
    db.execute("INSERT INTO video_retention_candidates(id,video_id,generation,stamp,title,reason,state,eligible_at,due_at,watched_users) VALUES (?1,?2,?3,?4,?5,?6,'pending',?7,?8,?9)",params![key,d.video,d.generation,stamp,title,reason,now(),now()+delay,json!(users).to_string()])?;
    Ok(key)
}

fn refresh(db: &mut Connection) -> anyhow::Result<usize> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut changed=tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='Download changed' WHERE state='pending' AND NOT EXISTS(SELECT 1 FROM youtube_downloads d WHERE d.video_id=video_retention_candidates.video_id AND d.generation=video_retention_candidates.generation AND d.state='ready')",[])?;
    changed+=tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='Storage evaluation restarted or file requires review' WHERE state='pending' AND (reason='storage_limit' OR EXISTS(SELECT 1 FROM video_retention_candidates attempted WHERE attempted.video_id=video_retention_candidates.video_id AND attempted.generation=video_retention_candidates.generation AND attempted.state IN ('blocked','executing')))",[])?;
    let ids = tx
        .prepare("SELECT video_id FROM youtube_downloads WHERE state='ready'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for video in ids {
        let Some(d) = download(&tx, &video)? else {
            continue;
        };
        if let Some(e) = eligibility(&tx, &d)? {
            changed+=tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='Watched eligibility changed' WHERE video_id=?1 AND reason='watched' AND state='pending' AND stamp<>?2",params![video,e.stamp])?;
            let exists=tx.query_row("SELECT EXISTS(SELECT 1 FROM video_retention_candidates WHERE video_id=?1 AND generation=?2 AND (state IN ('executing','blocked','complete') OR (state='pending' AND stamp=?3)))",params![video,d.generation,e.stamp],|r|r.get::<_,bool>(0))?;
            if !exists {
                insert_candidate(&tx, &d, "watched", &e.stamp, e.delay, &e.users)?;
                changed += 1;
            }
        } else {
            changed+=tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='Watched eligibility changed' WHERE video_id=?1 AND reason='watched' AND state='pending'",[video])?;
        }
    }
    tx.commit()?;
    Ok(changed)
}

/// The folder a download's file is in.
fn folder<'a>(folders: &'a Folders, d: &Download) -> &'a Path {
    folders.holding(Path::new(d.path.as_deref().unwrap_or_default()))
}

fn delete_file(folders: &Folders, d: &Download) -> anyhow::Result<()> {
    ensure!(
        d.video.len() == 11
            && d.video
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
        "Invalid downloaded video identity"
    );
    ensure!(
        uuid::Uuid::parse_str(&d.generation).is_ok(),
        "Invalid download file version"
    );
    let root = folder(folders, d)
        .canonicalize()
        .context("Download storage is unavailable")?;
    let directory = root.join(&d.video).join(&d.generation);
    let path = directory.join("media.mp4");
    // A download whose files are already gone has nothing left to delete. A file that is
    // still there but changed is never deleted.
    for gone in [&directory, &path] {
        match std::fs::symlink_metadata(gone) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_dir(&directory);
                let _ = std::fs::remove_dir(root.join(&d.video));
                return Ok(());
            }
            _ => {}
        }
    }
    ensure!(
        directory.canonicalize().ok().as_ref() == Some(&directory),
        "Download directory identity changed"
    );
    ensure!(d.path.as_ref().is_some_and(|recorded|Path::new(recorded).canonicalize().ok().as_ref()==Some(&path)),"Recorded download path changed");
    let metadata = std::fs::symlink_metadata(&path).context("Downloaded file is unavailable")?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink(),
        "Downloaded file identity changed"
    );
    ensure!(
        metadata.len() as i64 == d.size
            && d.modified.as_ref()
                == Some(
                    &metadata
                        .modified()?
                        .duration_since(UNIX_EPOCH)?
                        .as_nanos()
                        .to_string()
                ),
        "Downloaded file version changed"
    );
    std::fs::remove_file(&path).context("Could not delete downloaded file")?;
    // Only recorded media is ours. Unexpected sidecars keep the directory alive.
    let _ = std::fs::remove_dir(&directory);
    let _ = std::fs::remove_dir(root.join(&d.video));
    Ok(())
}

fn execute(
    db: &mut Connection,
    folders: &Folders,
    c: Candidate,
    automatic: bool,
    reserve: i64,
    actor: Option<&str>,
) -> anyhow::Result<bool> {
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure!(c.state == "pending", "This deletion is no longer scheduled");
    let d = download(&tx, &c.video)?.context("Download changed before deletion")?;
    ensure!(
        d.generation == c.generation,
        "Download file version changed"
    );
    // An unmounted media disk says nothing about the file, so the deletion stays scheduled.
    ensure!(
        folder(folders, &d).is_dir(),
        "Download storage is unavailable"
    );
    ensure!(
        !pinned(&tx, &c.video)? && !playing(&tx, &c.video)?,
        "The download is kept or playing"
    );
    if c.reason == "watched" {
        ensure!(
            eligibility(&tx, &d)?.is_some_and(|e| e.stamp == c.stamp),
            "Watched eligibility changed"
        );
        ensure!(
            !automatic || now() >= c.due,
            "The deletion countdown has not elapsed"
        );
    } else if automatic {
        ensure!(
            usage(&tx)?.unpinned_bytes.saturating_add(reserve) > policy(&tx)?.limit,
            "Storage is already below its limit"
        );
    }
    tx.execute(
        "UPDATE video_retention_candidates SET state='executing' WHERE id=?1",
        [&c.id],
    )?;
    tx.commit()?;
    // The storage writer remains held across the durable intent, file deletion,
    // and result. Pins, policy changes, and new playback cannot interleave.
    let result = delete_file(folders, &d);
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if let Err(error) = result {
        tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='File requires review' WHERE video_id=?1 AND state='pending'",[&c.video])?;
        tx.execute(
            "UPDATE video_retention_candidates SET state='blocked',error=?2 WHERE id=?1",
            params![c.id, error.to_string()],
        )?;
        tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,'auto_delete.blocked',?2,?3)",params![actor,c.video,now()])?;
        tx.commit()?;
        return Ok(false);
    }
    tx.execute(
        "DELETE FROM playback_sessions WHERE youtube_video_id=?1",
        [&c.video],
    )?;
    tx.execute(
        "DELETE FROM youtube_downloads WHERE video_id=?1 AND generation=?2",
        params![c.video, c.generation],
    )?;
    tx.execute(
        "DELETE FROM youtube_download_requests WHERE video_id=?1",
        [&c.video],
    )?;
    tx.execute(
        "INSERT INTO youtube_download_suppressed VALUES (?1) ON CONFLICT DO NOTHING",
        [&c.video],
    )?;
    tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='Download removed' WHERE video_id=?1 AND state='pending'",[&c.video])?;
    tx.execute(
        "UPDATE video_retention_candidates SET state='complete',error=NULL WHERE id=?1",
        [&c.id],
    )?;
    tx.execute(
        "INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,?2,?3,?4)",
        params![actor, format!("auto_delete.{}", c.reason), c.video, now()],
    )?;
    tx.commit()?;
    Ok(true)
}

fn evict(db: &mut Connection, folders: &Folders, reserve: i64) -> anyhow::Result<usize> {
    if usage(db)?.unpinned_bytes.saturating_add(reserve) <= policy(db)?.limit {
        return Ok(0);
    }
    let ids=db.prepare("SELECT d.video_id FROM youtube_downloads d WHERE d.state='ready' AND NOT EXISTS(SELECT 1 FROM youtube_state s WHERE s.video_id=d.video_id AND s.pinned=1) AND NOT EXISTS(SELECT 1 FROM video_retention_candidates c WHERE c.video_id=d.video_id AND c.generation=d.generation AND c.state IN ('blocked','executing')) ORDER BY d.completed_at,d.video_id")?.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut changed = 0;
    for video in ids {
        if usage(db)?.unpinned_bytes.saturating_add(reserve) <= policy(db)?.limit {
            break;
        }
        if playing(db, &video)? {
            continue;
        }
        let Some(d) = download(db, &video)? else {
            continue;
        };
        if !folder(folders, &d).is_dir() {
            continue;
        }
        let key = insert_candidate(db, &d, "storage_limit", &d.generation, 0, &[])?;
        let c = candidate(db, &key)?.context("Scheduled deletion disappeared")?;
        execute(db, folders, c, true, reserve, None)?;
        changed += 1;
    }
    Ok(changed)
}

pub(super) async fn evaluate(db: &Database, folders: Folders) -> anyhow::Result<usize> {
    db.write("auto_delete.evaluate",move|db| {
        // A crashed destructive attempt requires review, not an automatic retry.
        let mut changed=db.execute("UPDATE video_retention_candidates SET state='blocked',error='Deletion interrupted; inspect the file before retrying' WHERE state='executing'",[])?;
        changed+=refresh(db)?;
        let keys=db.prepare("SELECT id FROM video_retention_candidates WHERE state='pending' AND reason='watched' AND due_at<=?1 ORDER BY due_at")?.query_map([now()],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        for key in keys {
            let Some(c)=candidate(db,&key)? else {continue};
            if download(db,&c.video)?.is_some_and(|d|!folder(&folders,&d).is_dir()) {continue;}
            execute(db,&folders,c,true,0,None)?;changed+=1;
        }
        changed+=evict(db,&folders,0)?;
        Ok(changed)
    }).await
}

/// Every scheduled deletion and the latest `history` outcomes, with how many outcomes there are.
pub(super) async fn list(db: &Database, history: i64) -> anyhow::Result<(Vec<Value>, i64)> {
    db.read("auto_delete.list",move|db| {
        let items=db.prepare("SELECT id,video_id,title,state,reason,eligible_at,due_at,error,watched_users FROM video_retention_candidates WHERE state='pending' OR id IN (SELECT id FROM video_retention_candidates WHERE state<>'pending' ORDER BY eligible_at DESC,id LIMIT ?1)")?.query_map([history],|r|Ok(json!({"id":r.get::<_,String>(0)?,"video_id":r.get::<_,String>(1)?,"title":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"reason":r.get::<_,String>(4)?,"eligible_at":r.get::<_,i64>(5)?,"due_at":r.get::<_,i64>(6)?,"error":r.get::<_,Option<String>>(7)?,"watched_users":serde_json::from_str::<Value>(&r.get::<_,String>(8)?).unwrap_or_default(),"domain":"videos"})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let outcomes=db.query_row("SELECT COUNT(*) FROM video_retention_candidates WHERE state<>'pending'",[],|r|r.get::<_,i64>(0))?;
        Ok((items,outcomes))
    }).await
}

pub(super) async fn current_usage(db: &Database) -> anyhow::Result<VideoUsage> {
    db.read("auto_delete.usage", usage).await
}

pub(super) async fn action(
    db: &Database,
    folders: Folders,
    key: String,
    action: String,
    actor: String,
) -> anyhow::Result<bool> {
    db.write("auto_delete.action",move|db| {
        let Some(c)=candidate(db,&key)? else {return Ok(false)};
        ensure!(c.state=="pending","This deletion is no longer scheduled");
        if action=="keep" {
            let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            ensure!(download(&tx,&c.video)?.is_some_and(|d|d.generation==c.generation),"Download file version changed");
            tx.execute("INSERT INTO youtube_videos(user_id,video_id,title,privacy) SELECT ?1,video_id,title,'public' FROM youtube_videos WHERE video_id=?2 LIMIT 1 ON CONFLICT(user_id,video_id) DO NOTHING",params![actor,c.video])?;
            tx.execute("INSERT INTO youtube_state(user_id,video_id,pinned,updated_at) VALUES (?1,?2,1,?3) ON CONFLICT(user_id,video_id) DO UPDATE SET pinned=1,updated_at=excluded.updated_at",params![actor,c.video,now()])?;
            tx.execute("UPDATE video_retention_candidates SET state='kept',error=NULL WHERE video_id=?1 AND state='pending'",[&c.video])?;
            tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,'auto_delete.keep',?2,?3)",params![actor,c.video,now()])?;
            tx.commit()?;
        } else {
            ensure!(action=="delete","Unsupported deletion action");
            ensure!(execute(db,&folders,c,false,0,Some(&actor))?,"The file changed or could not be deleted; review its history");
        }
        Ok(true)
    }).await
}

pub(super) async fn admit(
    db: &Database,
    video: String,
    generation: String,
) -> anyhow::Result<bool> {
    db.read("auto_delete.admit",move|db| {
        ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM youtube_downloads WHERE video_id=?1 AND generation=?2 AND state='downloading')",params![video,generation],|r|r.get::<_,bool>(0))?,"Download was cancelled");
        Ok(budget_of(db,&video)?.is_none_or(|bytes|bytes>0))
    }).await
}

/// What admitting a download depends on: the limit, the space unpinned downloads hold, the
/// pins that exempt videos from it and the playback that keeps files from eviction.
pub(super) async fn capacity(db: &Database) -> anyhow::Result<[i64; 4]> {
    db.read("auto_delete.capacity", |db| {
        let pinned = db.query_row(
            "SELECT COUNT(*) FROM youtube_state WHERE pinned=1",
            [],
            |r| r.get(0),
        )?;
        let playing = db.query_row("SELECT COUNT(*) FROM playback_sessions WHERE youtube_video_id IS NOT NULL AND state IN ('ready','playing','paused') AND updated_at>?1",[now()-120],|r|r.get(0))?;
        Ok([policy(db)?.limit, usage(db)?.unpinned_bytes, pinned, playing])
    })
    .await
}

pub(super) async fn budget(db: &Database, video: String) -> anyhow::Result<Option<i64>> {
    db.read("auto_delete.budget", move |db| budget_of(db, &video))
        .await
}

/// The most a download may take: unbounded when pinned, else the limit less the space older
/// downloads keep while playing. Every other unpinned download can be evicted to make room.
fn budget_of(db: &Connection, video: &str) -> anyhow::Result<Option<i64>> {
    if pinned(db, video)? {
        return Ok(None);
    }
    Ok(Some(policy(db)?.limit - held(db)?))
}

/// Evicts the oldest unpinned downloads until a finished one of `size` bytes fits the limit.
/// Nothing is evicted when playback keeps too much space for it to fit.
pub(crate) fn make_room(
    db: &mut Connection,
    folders: &Folders,
    video: &str,
    size: i64,
) -> anyhow::Result<bool> {
    let Some(budget) = budget_of(db, video)? else {
        return Ok(true);
    };
    if size > budget {
        return Ok(false);
    }
    evict(db, folders, size)?;
    Ok(usage(db)?.unpinned_bytes.saturating_add(size) <= policy(db)?.limit)
}

pub(crate) fn remove_ready(db: &Connection, folders: &Folders, video: &str) -> anyhow::Result<()> {
    if let Some(d) = download(db, video)? {
        delete_file(folders, &d)?;
    }
    Ok(())
}
