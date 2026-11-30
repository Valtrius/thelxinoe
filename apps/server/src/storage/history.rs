//! Database operations for history.
use super::*;
use thelxinoe_database::Database;

pub(super) async fn history(
    db: &Database,
    user: Option<String>,
    platform: String,
    cutoff: Option<i64>,
    until: i64,
    before: Option<(i64, i64)>,
) -> anyhow::Result<Value> {
    db.read("history.history", move|db|{
        let before_started=before.as_ref().map(|cursor|cursor.0);
        let before_id=before.as_ref().map(|cursor|cursor.1);
        // Episodes are stored by name; the show and episode number prefix them unless the
        // name is the catalog fallback, which already starts with both.
        let items=db.prepare("SELECT h.id,h.media_id,CASE h.platform WHEN 'movies' THEN 'movie' WHEN 'shows' THEN 'episode' WHEN 'music' THEN 'track' ELSE h.platform END,CASE WHEN show.title IS NULL OR h.media_title=e.title THEN h.media_title ELSE show.title||' · '||printf('S%02dE%02d',season.sort_number,e.sort_number)||' · '||h.media_title END,h.edition,u.id,u.username,h.device_name,h.started_at,h.updated_at,h.ended_at,h.position,h.duration,h.played_seconds,h.state FROM playback_history h JOIN users u ON u.id=h.user_id LEFT JOIN media e ON e.id=h.media_id AND h.platform='shows' LEFT JOIN media season ON season.id=e.parent_id LEFT JOIN media_cards show ON show.id=season.parent_id WHERE (?1 IS NULL OR h.user_id=?1) AND (?2='all' OR h.platform=?2) AND NOT EXISTS (SELECT 1 FROM settings WHERE key='online.'||h.platform||'.enabled' AND value='false') AND (?3 IS NULL OR h.started_at>=?3) AND h.started_at<=?4 AND (?5 IS NULL OR h.started_at<?5 OR (h.started_at=?5 AND h.id<?6)) ORDER BY h.started_at DESC,h.id DESC LIMIT 100")?.query_map(params![user,platform,cutoff,until,before_started,before_id],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"media_id":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"title":r.get::<_,String>(3)?,"edition":r.get::<_,String>(4)?,"user_id":r.get::<_,String>(5)?,"username":r.get::<_,String>(6)?,"device":r.get::<_,String>(7)?,"started_at":r.get::<_,i64>(8)?,"updated_at":r.get::<_,i64>(9)?,"ended_at":r.get::<_,Option<i64>>(10)?,"position":r.get::<_,f64>(11)?,"duration":r.get::<_,f64>(12)?,"played_seconds":r.get::<_,f64>(13)?,"state":r.get::<_,String>(14)?})))?.collect::<std::result::Result<Vec<_>,_>>()?;
        let next_before=items.last().filter(|_|items.len()==100).map(|item|json!([item["started_at"].clone(),item["id"].clone()]).to_string());
        Ok(json!({"items":items,"next_before":next_before}))
    }).await
}

pub(super) async fn audit(db: &Database, filter: AuditFilter) -> anyhow::Result<Value> {
    // `action` accepts a comma-separated set so a whole category can be filtered.
    let actions = filter
        .action
        .map(|action| serde_json::to_string(&action.split(',').collect::<Vec<_>>()))
        .transpose()?;
    db.read("history.audit", move |db| {
        // A missing actor_id is a system event; an actor_id without a user row is a deleted user.
        let items = db
            .prepare(
                "SELECT a.id,a.action,a.target,a.created_at,a.actor_id,u.username FROM audit a
             LEFT JOIN users u ON u.id=a.actor_id
             WHERE (?1 IS NULL OR a.id<?1)
               AND (?2 IS NULL OR CASE ?2 WHEN 'system' THEN a.actor_id IS NULL
                    WHEN 'deleted' THEN a.actor_id IS NOT NULL AND u.id IS NULL
                    ELSE a.actor_id=?2 END)
               AND (?3 IS NULL OR a.action IN (SELECT value FROM json_each(?3)))
             ORDER BY a.id DESC LIMIT 100",
            )?
            .query_map(params![filter.before, filter.user, actions], |r| {
                Ok(json!({
                    "id":r.get::<_,i64>(0)?, "action":r.get::<_,String>(1)?,
                    "target":r.get::<_,String>(2)?, "created_at":r.get::<_,i64>(3)?,
                    "actor_id":r.get::<_,Option<String>>(4)?, "actor":r.get::<_,Option<String>>(5)?
                }))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let actors = db
            .prepare(
                "SELECT DISTINCT CASE WHEN a.actor_id IS NULL THEN 'system' WHEN u.id IS NULL THEN 'deleted' ELSE a.actor_id END,
                    CASE WHEN a.actor_id IS NULL THEN 'System' WHEN u.id IS NULL THEN 'Deleted user' ELSE u.username END,
                    CASE WHEN a.actor_id IS NULL THEN 1 WHEN u.id IS NULL THEN 2 ELSE 0 END
             FROM audit a LEFT JOIN users u ON u.id=a.actor_id ORDER BY 3,2,1",
            )?
            .query_map([], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"username":r.get::<_,String>(1)?}))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let actions = db
            .prepare("SELECT DISTINCT action FROM audit ORDER BY action")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(json!({
            "next_before": items.last().map(|i|i["id"].clone()).filter(|_|items.len()==100),
            "items": items, "actors": actors, "actions": actions
        }))
    })
    .await
}

pub(crate) fn record(
    tx: &rusqlite::Transaction<'_>,
    playback: &str,
    position: f64,
    state: &str,
    seconds: f64,
) -> anyhow::Result<()> {
    let at = now();
    record_between(tx, playback, position, state, seconds, at, at)
}

/// Records playback `playback` that started at `started` and was last reported at `at`.
pub(crate) fn record_between(
    tx: &rusqlite::Transaction<'_>,
    playback: &str,
    position: f64,
    state: &str,
    seconds: f64,
    started: i64,
    at: i64,
) -> anyhow::Result<()> {
    tx.execute(
        "INSERT INTO playback_history(playback_id,user_id,platform,media_id,media_title,content_type,edition,device_name,started_at,updated_at,ended_at,position,duration,played_seconds,state)
         SELECT p.id,p.user_id,
                CASE
                  WHEN p.media_id IS NOT NULL THEN CASE c.kind WHEN 'movie' THEN 'movies' WHEN 'episode' THEN 'shows' WHEN 'track' THEN 'music' END
                  WHEN p.youtube_video_id IS NOT NULL THEN 'youtube'
                  WHEN p.live_media_id LIKE 'twitch:%' THEN 'twitch'
                  WHEN p.live_media_id LIKE 'kick:%' THEN 'kick'
                END,
                COALESCE(p.media_id,'youtube:'||p.youtube_video_id,p.live_media_id),
                COALESCE(c.title,y.title,l.title),
                CASE
                  WHEN p.media_id IS NOT NULL THEN c.kind
                  WHEN p.youtube_video_id IS NOT NULL THEN
                    CASE
                      WHEN y.broadcast='live' THEN 'live'
                      WHEN y.broadcast='upcoming' THEN 'upcoming'
                      WHEN y.is_short=1 THEN 'short'
                      WHEN y.broadcast='replay' THEN 'live_replay'
                      ELSE 'upload'
                    END
                  ELSE 'live'
                END,
                p.edition,s.name,?6,?2,CASE WHEN ?4='stopped' THEN ?2 ELSE NULL END,?3,p.duration,?5,?4
         FROM playback_sessions p
         JOIN sessions s ON s.id=p.auth_session_id
         LEFT JOIN media_cards c ON c.id=p.media_id
         LEFT JOIN youtube_videos y ON y.user_id=p.user_id AND y.video_id=p.youtube_video_id
         LEFT JOIN live_media l ON l.id=p.live_media_id
         WHERE p.id=?1 AND COALESCE(c.title,y.title,l.title) IS NOT NULL
         ON CONFLICT(playback_id,platform) DO UPDATE SET
           updated_at=excluded.updated_at,
           ended_at=excluded.ended_at,
           position=excluded.position,
           played_seconds=playback_history.played_seconds+excluded.played_seconds,
           state=excluded.state",
        params![playback, at, position, state, seconds, started],
    )?;
    Ok(())
}

/// Ends the history of playback that stopped reporting. Playback maintenance runs this on the
/// writer every 10 seconds, so it reads only open rows, through `playback_history_open`.
pub(super) const FINISH_STALE: &str = "UPDATE playback_history SET ended_at=updated_at,state='stopped'
     WHERE ended_at IS NULL
       AND NOT EXISTS(
         SELECT 1
         FROM playback_sessions p
         JOIN sessions s ON s.id=p.auth_session_id
         WHERE p.id=playback_history.playback_id
           AND p.state IN ('playing','paused')
           AND s.expires_at>?1
           AND p.updated_at>?2
           AND (
             (playback_history.platform='youtube' AND 'youtube:'||p.youtube_video_id=playback_history.media_id)
             OR (playback_history.platform IN ('twitch','kick') AND p.live_media_id=playback_history.media_id)
             OR (playback_history.platform IN ('movies','shows','music') AND p.media_id=playback_history.media_id)
           )
       )";

pub(crate) fn finish_stale(db: &rusqlite::Connection) -> anyhow::Result<()> {
    db.execute(FINISH_STALE, params![now(), now() - 120])?;
    Ok(())
}

pub(crate) fn delete_provider(
    tx: &rusqlite::Transaction<'_>,
    user: &str,
    platform: &str,
) -> anyhow::Result<()> {
    tx.execute(
        "DELETE FROM playback_history WHERE user_id=?1 AND platform=?2",
        params![user, platform],
    )?;
    Ok(())
}
