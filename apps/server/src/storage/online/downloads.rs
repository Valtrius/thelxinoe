//! Database operations for online.downloads.
use super::*;
use thelxinoe_database::Database;

pub(super) async fn authorize(user: String, video: String, db: &Database) -> anyhow::Result<bool> {
    db.read("online.downloads.authorize", move |db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM youtube_videos WHERE user_id=?1 AND video_id=?2)",
            params![user, video],
            |r| r.get::<_, bool>(0),
        )?)
    })
    .await
}

pub(super) async fn enabled(db: &Database) -> anyhow::Result<bool> {
    db.read("online.downloads.enabled", |db| {
        Ok(db
            .query_row(
                "SELECT value='true' FROM settings WHERE key='youtube_downloads'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false))
    })
    .await
}

pub(super) async fn remove(
    db: &Database,
    video: String,
    root: PathBuf,
    user: String,
) -> anyhow::Result<bool> {
    db.write("online.downloads.remove", move|db|{
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let protected=tx.query_row("SELECT EXISTS(SELECT 1 FROM youtube_video_state WHERE video_id=?1 AND user_id<>?2 AND (watchlist=1 OR pinned=1)) OR EXISTS(SELECT 1 FROM youtube_download_requests WHERE video_id=?1 AND user_id<>?2) OR EXISTS(SELECT 1 FROM playback_sessions WHERE youtube_video_id=?1 AND state IN ('ready','playing','paused') AND updated_at>?3)",params![video,user,now()-120],|r|r.get::<_,bool>(0))?;
        if protected {return Ok(false);}
        crate::auto_delete::remove_ready(&tx,&root,&video)?;
        // A running worker observes cancellation and removes its own partial output.
        tx.execute("DELETE FROM youtube_downloads WHERE video_id=?1",[&video])?;
        tx.execute("DELETE FROM youtube_download_requests WHERE video_id=?1",[&video])?;
        tx.execute("UPDATE video_retention_candidates SET state='cancelled',error='Download removed manually' WHERE video_id=?1 AND state='pending'",[&video])?;
        tx.execute("INSERT INTO youtube_download_suppressed VALUES(?1) ON CONFLICT DO NOTHING",[video])?;
        tx.commit()?;Ok(true)
    }).await
}

pub(super) async fn maintain_watchlists_write_youtube_watchlist_items(
    db: &Database,
) -> anyhow::Result<Vec<String>> {
    db.write("online.downloads.maintain_watchlists_write_youtube_watchlist_items", |db|{
        let due=now();
        let users=db.prepare("SELECT DISTINCT i.user_id FROM youtube_watchlist_items i JOIN youtube_watchlists w ON w.id=i.watchlist_id JOIN youtube_state s ON s.user_id=i.user_id AND s.video_id=i.video_id WHERE w.auto_remove_watched=1 AND s.watched=1 AND i.remove_at<=?1")?.query_map([due],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        db.execute("DELETE FROM youtube_watchlist_items WHERE remove_at<=?1 AND EXISTS(SELECT 1 FROM youtube_watchlists w JOIN youtube_state s ON s.user_id=w.user_id WHERE w.id=youtube_watchlist_items.watchlist_id AND w.auto_remove_watched=1 AND s.video_id=youtube_watchlist_items.video_id AND s.watched=1)",[due])?;
        Ok(users)
    }).await
}

pub(super) async fn maintain_watchlists_read_youtube_watchlist_items(
    db: &Database,
) -> anyhow::Result<Option<String>> {
    db.read("online.downloads.maintain_watchlists_read_youtube_watchlist_items", |db|Ok(db.query_row("SELECT i.video_id FROM youtube_watchlist_items i JOIN youtube_watchlists w ON w.id=i.watchlist_id JOIN youtube_videos v ON v.user_id=i.user_id AND v.video_id=i.video_id WHERE w.auto_download=1 AND v.metadata_at>0 AND v.available=1 AND v.privacy='public' AND v.broadcast IN ('none','replay') AND NOT EXISTS(SELECT 1 FROM youtube_downloads d WHERE d.video_id=i.video_id) AND NOT EXISTS(SELECT 1 FROM youtube_download_suppressed b WHERE b.video_id=i.video_id) ORDER BY i.added_at LIMIT 1",[],|r|r.get::<_,String>(0)).optional()?)).await
}

pub(super) async fn maintain_watchlists_write_youtube_media(
    bundle: tools::OnlineSnapshot,
    video: String,
    db: &Database,
) -> anyhow::Result<()> {
    db.write("online.downloads.maintain_watchlists_write_youtube_media", move|db|{
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO youtube_media(video_id) VALUES(?1) ON CONFLICT DO NOTHING",[&video])?;
        tx.execute("INSERT INTO youtube_downloads(video_id,generation,state,tools,requested_at,updated_at) SELECT ?1,?2,'queued',?3,?4,?4 WHERE EXISTS(SELECT 1 FROM youtube_watchlist_items i JOIN youtube_watchlists w ON w.id=i.watchlist_id WHERE i.video_id=?1 AND w.auto_download=1) AND NOT EXISTS(SELECT 1 FROM youtube_download_suppressed WHERE video_id=?1) ON CONFLICT DO NOTHING",params![video,thelxinoe_core::id(),serde_json::to_string(&bundle)?,now()])?;
        tx.commit()?;Ok(())
    }).await
}

pub(super) async fn configure(db: &Database, enabled: bool, p: Principal) -> anyhow::Result<()> {
    db.write("online.downloads.configure", move |db| {let tx=db.transaction()?; tx.execute("INSERT INTO settings VALUES ('youtube_downloads',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[enabled.to_string()])?;tx.execute("INSERT INTO audit(actor_id,action,target,created_at) VALUES (?1,'online.downloads.configure',?2,?3)",params![p.user.id,enabled.to_string(),now()])?;tx.commit()?;Ok(())}).await
}

pub(super) async fn status(db: &Database, video: String) -> anyhow::Result<Option<Value>> {
    db.read("online.downloads.status", move |db| Ok(db.query_row("SELECT state,size,error,downloaded_bytes,total_bytes,eta_seconds,media_kind,probe,retry_at FROM youtube_downloads WHERE video_id=?1",[video],|r|{let format=super::format(r.get::<_,Option<String>>(7)?.as_deref());let kind=r.get::<_,Option<String>>(6)?;Ok(json!({"state":super::client_state(&r.get::<_,String>(0)?,kind.as_deref()),"size":r.get::<_,Option<i64>>(1)?,"error":r.get::<_,Option<String>>(2)?,"downloaded_bytes":r.get::<_,i64>(3)?,"total_bytes":r.get::<_,Option<i64>>(4)?,"eta_seconds":r.get::<_,Option<i64>>(5)?,"media_kind":kind,"width":format.width,"height":format.height,"frame_rate":format.frame_rate,"retry_at":r.get::<_,Option<i64>>(8)?}))}).optional()?)).await
}

pub(super) async fn request_for(
    bundle: tools::OnlineSnapshot,
    p: Principal,
    db: &Database,
    video: String,
) -> anyhow::Result<bool> {
    db.write("online.downloads.request_for", move |db| {
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO youtube_download_requests(user_id,video_id,requested_at) VALUES (?1,?2,?3) ON CONFLICT(user_id,video_id) DO UPDATE SET requested_at=excluded.requested_at",params![p.user.id,video,now()])?;
        tx.execute("INSERT INTO youtube_media(video_id) VALUES (?1) ON CONFLICT DO NOTHING",[&video])?;
        tx.execute("DELETE FROM youtube_download_suppressed WHERE video_id=?1",[&video])?;
        tx.execute("INSERT INTO youtube_downloads(video_id,generation,state,tools,requested_at,updated_at) VALUES (?1,?2,'queued',?3,?4,?4) ON CONFLICT(video_id) DO UPDATE SET generation=excluded.generation,state='queued',tools=excluded.tools,error=NULL,path=NULL,size=NULL,modified=NULL,probe=NULL,completed_at=NULL,downloaded_bytes=0,total_bytes=NULL,eta_seconds=NULL,media_kind=NULL,retries=0,retry_at=NULL,updated_at=excluded.updated_at WHERE youtube_downloads.state IN ('failed','unavailable','extractor_authentication_required','network_blocked')",params![video,thelxinoe_core::id(),serde_json::to_string(&bundle)?,now()])?;
        tx.commit()?;Ok(true)
    }).await
}

pub(super) async fn source(
    video: String,
    root: PathBuf,
    db: &Database,
) -> anyhow::Result<Option<Source>> {
    db.read("online.downloads.source", move |db| Ok(db.query_row("SELECT generation,path,size,modified,probe FROM youtube_downloads WHERE video_id=?1 AND state='ready'",[&video],|r|Ok(Source {id:video.clone(),media_id:format!("youtube:{video}"),generation:r.get(0)?,edition:"public".into(),path:PathBuf::from(r.get::<_,String>(1)?),root,size:r.get::<_,i64>(2)? as u64,modified:r.get(3)?,probe:serde_json::from_str(&r.get::<_,String>(4)?).unwrap_or_default()})).optional()?)).await
}

/// Mark a ready download whose file is missing or changed as failed; its row no longer
/// claims cache space, and a new request downloads it again.
pub(super) async fn invalidate(
    video: String,
    generation: String,
    db: &Database,
) -> anyhow::Result<()> {
    db.write("online.downloads.invalidate", move |db| {
        db.execute(
            "UPDATE youtube_downloads SET state='failed',error='The downloaded copy is missing or changed',updated_at=?3 WHERE video_id=?1 AND generation=?2 AND state='ready'",
            params![video, generation, now()],
        )?;
        Ok(())
    })
    .await
}

pub(super) async fn recover_downloads(db: &Database) -> anyhow::Result<()> {
    db.write("online.downloads.recover_downloads", |db| {
        db.execute(
            "UPDATE youtube_downloads SET state='queued' WHERE state='downloading'",
            [],
        )?;
        Ok(())
    })
    .await
}

/// Whether anyone still wants the download `d`.
const INTEREST: &str = "(EXISTS(SELECT 1 FROM youtube_video_state s WHERE s.video_id=d.video_id AND (s.watchlist=1 OR s.pinned=1)) OR EXISTS(SELECT 1 FROM youtube_download_requests r WHERE r.video_id=d.video_id))";

/// The next download to attempt, other than the `parked` ones: a queued one, or a failed one
/// whose retry is due, which then uses `tools`. While a download YouTube blocked waits to
/// retry, none starts, as others would meet the same block. Also returns whether it was
/// waiting for space, and its retries so far.
pub(super) async fn claim_download(
    db: &Database,
    parked: Vec<String>,
    tools: Option<tools::OnlineSnapshot>,
) -> anyhow::Result<Option<(String, String, String, bool, u32)>> {
    let parked = serde_json::to_string(&parked)?;
    db.write("online.downloads.claim_download", move |db| {
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(&format!("UPDATE youtube_downloads AS d SET retry_at=NULL WHERE retry_at IS NOT NULL AND NOT {INTEREST}"),[])?;
        let row=tx.query_row(&format!("SELECT video_id,generation,tools,state='waiting_for_space',retries,retry_at IS NOT NULL FROM youtube_downloads d WHERE (state IN ('queued','waiting_for_space') OR (retry_at<=?2 AND ?3)) AND video_id NOT IN (SELECT value FROM json_each(?1)) AND {INTEREST} AND NOT EXISTS(SELECT 1 FROM youtube_downloads b WHERE b.state='network_blocked' AND b.retry_at>?2) ORDER BY retries DESC,updated_at LIMIT 1"),params![parked,now(),tools.is_some()],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,bool>(3)?,r.get::<_,u32>(4)?,r.get::<_,bool>(5)?))).optional()?;
        let Some((video,mut generation,mut bundle,waiting,retries,retry))=row else {tx.commit()?;return Ok(None);};
        if retry && let Some(tools)=&tools {
            generation=thelxinoe_core::id();
            bundle=serde_json::to_string(tools)?;
            tx.execute("UPDATE youtube_downloads SET generation=?2,tools=?3,error=NULL,retry_at=NULL,downloaded_bytes=0,total_bytes=NULL,eta_seconds=NULL,media_kind=NULL WHERE video_id=?1",params![video,generation,bundle])?;
        }
        // An attempt that stopped while processing starts over downloading.
        tx.execute("UPDATE youtube_downloads SET state='downloading',media_kind=NULLIF(media_kind,?3),updated_at=?2 WHERE video_id=?1",params![video,now(),PROCESSING])?;
        tx.commit()?;Ok(Some((video,generation,bundle,waiting,retries)))
    }).await
}

/// Records an attempt's outcome and what users are told about it; a failed one retries
/// `retry` seconds later.
pub(super) async fn finish_download(
    status: &'static str,
    reason: Option<&'static str>,
    video: String,
    generation: String,
    retry: Option<i64>,
    db: &Database,
) -> anyhow::Result<()> {
    db.write("online.downloads.finish_download", move |db| {db.execute("UPDATE youtube_downloads SET state=?3,error=?6,retries=retries+(?5 IS NOT NULL),retry_at=?4+?5,updated_at=?4 WHERE video_id=?1 AND generation=?2 AND state='downloading'",params![video,generation,status,now(),retry,reason])?;Ok(())}).await
}

pub(super) async fn publish_progress(
    id: String,
    db: &Database,
) -> anyhow::Result<(Option<Value>, Vec<String>)> {
    db.read("online.downloads.publish_progress", move|db|{
        let progress=db.query_row("SELECT generation,state,size,downloaded_bytes,total_bytes,eta_seconds,media_kind,probe,retry_at FROM youtube_downloads WHERE video_id=?1",[&id],|r|{let format=super::format(r.get::<_,Option<String>>(7)?.as_deref());let kind=r.get::<_,Option<String>>(6)?;Ok(json!({"video_id":id,"generation":r.get::<_,String>(0)?,"state":super::client_state(&r.get::<_,String>(1)?,kind.as_deref()),"size":r.get::<_,Option<i64>>(2)?,"downloaded_bytes":r.get::<_,i64>(3)?,"total_bytes":r.get::<_,Option<i64>>(4)?,"eta_seconds":r.get::<_,Option<i64>>(5)?,"media_kind":kind,"width":format.width,"height":format.height,"frame_rate":format.frame_rate,"retry_at":r.get::<_,Option<i64>>(8)?}))}).optional()?;
        let users=db.prepare("SELECT user_id FROM youtube_videos WHERE video_id=?1")?.query_map([id],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((progress,users))
    }).await
}

pub(super) async fn publish_download(
    target: PathBuf,
    metadata: std::fs::Metadata,
    value: Value,
    video: String,
    generation: String,
    root: PathBuf,
    db: &Database,
) -> anyhow::Result<bool> {
    db.write("online.downloads.publish_download", move |db| {
        ensure!(db.query_row("SELECT EXISTS(SELECT 1 FROM youtube_downloads WHERE video_id=?1 AND generation=?2 AND state='downloading')",params![video,generation],|r|r.get::<_,bool>(0))?,"Download was cancelled");
        if !crate::auto_delete::make_room(db,&root,&video,metadata.len() as i64)? {return Ok(false);}
        let tx=db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed=tx.execute("UPDATE youtube_downloads SET path=?3,size=?4,modified=?5,probe=?6,state='ready',error=NULL,retries=0,completed_at=?7,updated_at=?7 WHERE video_id=?1 AND generation=?2 AND state='downloading'",params![video,generation,target.to_string_lossy(),metadata.len() as i64,metadata.modified()?.duration_since(UNIX_EPOCH)?.as_nanos().to_string(),serde_json::to_string(&value)?,now()])?;
        ensure!(changed==1,"Download was cancelled");tx.commit()?;Ok(true)
    }).await
}

/// A video only becomes watched once its playback ends past the threshold, never while it plays.
pub(crate) fn record_state(
    tx: &rusqlite::Transaction<'_>,
    user: &str,
    video: &str,
    position: f64,
    duration: f64,
    stopped: bool,
) -> anyhow::Result<()> {
    record_state_at(tx, user, video, position, duration, stopped, now())
}

/// [`record_state`] for playback that was last reported at `at`.
pub(crate) fn record_state_at(
    tx: &rusqlite::Transaction<'_>,
    user: &str,
    video: &str,
    position: f64,
    duration: f64,
    stopped: bool,
    at: i64,
) -> anyhow::Result<()> {
    let finished = stopped && duration > 0.0 && crate::watching::finished(position, duration);
    tx.execute("INSERT INTO youtube_state(user_id,video_id,watched,position,updated_at) SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM youtube_videos WHERE user_id=?1 AND video_id=?2) ON CONFLICT(user_id,video_id) DO UPDATE SET watched=MAX(watched,excluded.watched),position=excluded.position,updated_at=excluded.updated_at",params![user,video,finished,if duration>0.0 {position}else{0.0},at])?;
    if finished {
        super::super::watchlists::finish_playback(tx, user, video)?;
    }
    Ok(())
}

pub(super) async fn save_progress(
    db: &Database,
    id: String,
    version: String,
    progress: (i64, Option<i64>, Option<i64>, &'static str),
) -> anyhow::Result<usize> {
    db.write("online.downloads.save_progress", move|db|Ok(db.execute("UPDATE youtube_downloads SET downloaded_bytes=?3,total_bytes=?4,eta_seconds=?5,media_kind=?6 WHERE video_id=?1 AND generation=?2 AND state='downloading'",params![id,version,progress.0,progress.1,progress.2,progress.3])?)).await
}

/// Notes that yt-dlp is putting the downloaded streams together; changes nothing when that
/// was already known.
pub(super) async fn save_processing(
    db: &Database,
    id: String,
    version: String,
) -> anyhow::Result<usize> {
    db.write("online.downloads.save_processing", move|db|Ok(db.execute("UPDATE youtube_downloads SET eta_seconds=NULL,media_kind=?3 WHERE video_id=?1 AND generation=?2 AND state='downloading' AND media_kind IS NOT ?3",params![id,version,PROCESSING])?)).await
}

pub(super) async fn has_interest(
    db: &Database,
    video: String,
    generation: String,
) -> anyhow::Result<bool> {
    db.read("online.downloads.has_interest", move |db| Ok(db.query_row("SELECT (EXISTS(SELECT 1 FROM youtube_video_state WHERE video_id=?1 AND (watchlist=1 OR pinned=1)) OR EXISTS(SELECT 1 FROM youtube_download_requests WHERE video_id=?1)) AND EXISTS(SELECT 1 FROM youtube_downloads WHERE video_id=?1 AND generation=?2 AND state='downloading')",params![video,generation],|r|r.get::<_,bool>(0))?)).await
}
