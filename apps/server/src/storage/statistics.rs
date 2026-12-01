//! Database operations for statistics.
use super::*;
use thelxinoe_database::Database;

pub(super) async fn overview(
    range: String,
    platform: String,
    zone: Tz,
    db: &Database,
    user: Option<String>,
    admin: bool,
) -> anyhow::Result<Value> {
    db.read("statistics.overview", move |db| {
        aggregate(
            db,
            user.as_deref(),
            zone,
            &range,
            &platform,
            admin,
            Utc::now(),
        )
    })
    .await
}

pub(crate) fn record(
    tx: &rusqlite::Transaction<'_>,
    playback: &str,
    input: &Progress,
) -> anyhow::Result<f64> {
    record_at(tx, playback, input, Utc::now().timestamp_millis())
}

pub(super) fn record_at(
    tx: &rusqlite::Transaction<'_>,
    playback: &str,
    input: &Progress,
    at: i64,
) -> anyhow::Result<f64> {
    let (user, media, duration, created, old_position, old_state, reported_at_ms, client_active_seconds): (String,String,f64,i64,f64,String,Option<i64>,Option<f64>) = tx.query_row(
        "SELECT user_id,COALESCE(media_id,'youtube:'||youtube_video_id,live_media_id),duration,created_at,position,state,reported_at_ms,client_active_seconds FROM playback_sessions WHERE id=?1", [playback],
        |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?)),
    )?;
    let previous = reported_at_ms.map(|reported_at_ms| (reported_at_ms, client_active_seconds));
    let since = previous
        .map(|p| p.0)
        .unwrap_or(created * 1000)
        .max(at - 30_000)
        .min(at);
    let elapsed = (at - since) as f64 / 1000.0;
    let advanced = input.position - old_position;
    let seconds = if let Some(counter) = input.active_seconds {
        // Cumulative counters survive duplicate reports and request retries.
        // Bound them by server wall time, so a seek cannot create watch time.
        (counter - previous.and_then(|p| p.1).unwrap_or(0.0)).clamp(0.0, elapsed)
    } else if previous.is_some()
        && old_state == "playing"
        && advanced >= 0.0
        && advanced <= elapsed * 2.0 + 2.0
    {
        // Jellyfin clients only provide playhead samples.
        advanced.min(elapsed)
    } else {
        0.0
    };
    let counter = input
        .active_seconds
        .map(|value| value.max(previous.and_then(|p| p.1).unwrap_or(0.0)));
    tx.execute(
        "UPDATE playback_sessions SET reported_at_ms=?2,client_active_seconds=?3 WHERE id=?1",
        params![playback, at, counter],
    )?;
    credit(
        tx,
        Played {
            user: &user,
            media: &media,
            duration,
            position: input.position,
            state: &input.state,
        },
        seconds,
        since,
        at,
    )
}

/// Records playback `playback` that happened between `since` and `at`, in milliseconds,
/// away from the server: `active_seconds` of it count, at most the time between them.
pub(crate) fn record_span(
    tx: &rusqlite::Transaction<'_>,
    playback: &str,
    position: f64,
    active_seconds: f64,
    since: i64,
    at: i64,
) -> anyhow::Result<f64> {
    let (user, media, duration): (String, String, f64) = tx.query_row(
        "SELECT user_id,COALESCE(media_id,'youtube:'||youtube_video_id,live_media_id),duration FROM playback_sessions WHERE id=?1",
        [playback],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let seconds = active_seconds.clamp(0.0, (at - since).max(0) as f64 / 1000.0);
    credit(
        tx,
        Played {
            user: &user,
            media: &media,
            duration,
            position,
            state: "stopped",
        },
        seconds,
        since,
        at,
    )
}

/// The played item and where a report left it.
struct Played<'a> {
    user: &'a str,
    media: &'a str,
    duration: f64,
    position: f64,
    state: &'a str,
}

/// Credits `seconds` of `played` to the minutes between `since` and `at`.
fn credit(
    tx: &rusqlite::Transaction<'_>,
    played: Played<'_>,
    seconds: f64,
    since: i64,
    at: i64,
) -> anyhow::Result<f64> {
    let Played {
        user,
        media,
        duration,
        position,
        state,
    } = played;
    let media = media.to_owned();
    let source = source(&media);
    // Prepared/prefetched or cancelled media has not been played. In particular,
    // restoring a nonzero resume point alone does not count as a new start.
    if state != "playing"
        && seconds == 0.0
        && tx
            .query_row(&source.statistic("1"), params![user, media], |_| Ok(()))
            .optional()?
            .is_none()
    {
        return Ok(0.0);
    }
    let read = |r: &rusqlite::Row<'_>| {
        Ok(Snapshot {
            platform: r.get(0)?,
            title: r.get(1)?,
            channel: r.get(2)?,
            name: r.get(3)?,
            category: r.get(4)?,
            content_type: r.get(5)?,
        })
    };
    let snapshot = match tx
        .query_row(source.metadata, params![user, source.key], read)
        .optional()?
    {
        // An item without a channel counts as its own channel.
        Some(mut s) => {
            if s.channel.is_empty() {
                s.channel = media.clone();
            }
            if s.name.is_empty() {
                s.name = s.title.clone();
            }
            Some(s)
        }
        // Media that is gone keeps the details its statistics already recorded.
        None => tx
            .query_row(
                &source.statistic(
                    "platform,media_title,channel_id,channel_name,category_name,content_type",
                ),
                params![user, media],
                read,
            )
            .optional()?,
    };
    let Some(s) = snapshot else {
        return Ok(seconds);
    };
    let timestamp = at / 1000;
    tx.execute("INSERT INTO playback_statistics VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?9,?10,?11)
        ON CONFLICT(user_id,platform,media_id) DO UPDATE SET first_played_at=MIN(first_played_at,excluded.first_played_at),last_played_at=MAX(last_played_at,excluded.last_played_at),media_title=excluded.media_title,channel_id=excluded.channel_id,channel_name=excluded.channel_name,category_name=excluded.category_name,content_type=excluded.content_type,duration=excluded.duration,completed=MAX(completed,excluded.completed)",
        params![user,s.platform,media,s.title,s.channel,s.name,s.category,s.content_type,timestamp,duration,duration>0.0 && crate::watching::finished(position,duration)])?;
    // Split intervals crossing minutes, hours and local dates instead of
    // attributing an entire long session to the day on which it started.
    let mut cursor = since;
    while seconds > 0.0 && cursor < at {
        let bucket = cursor.div_euclid(60_000) * 60;
        let end = ((bucket + 60) * 1000).min(at);
        let part = seconds * (end - cursor) as f64 / (at - since) as f64;
        tx.execute("INSERT INTO playback_activity(user_id,bucket_started_at,platform,media_id,active_seconds,media_title,channel_id,channel_name,category_name,content_type)
            VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
            ON CONFLICT(user_id,bucket_started_at,platform,media_id) DO UPDATE SET active_seconds=active_seconds+excluded.active_seconds,media_title=excluded.media_title,channel_id=excluded.channel_id,channel_name=excluded.channel_name,category_name=excluded.category_name,content_type=excluded.content_type",
            params![user,bucket,s.platform,media,part,s.title,s.channel,s.name,s.category,s.content_type])?;
        cursor = end;
    }
    Ok(seconds)
}

/// Where a played item's statistics come from, chosen by its ID prefix so each progress
/// report reads single rows by key instead of scanning every source.
pub(super) struct Source<'a> {
    /// The platforms its statistics are filed under, as SQL.
    platforms: &'static str,
    /// Reads platform, title, channel, channel name, category and content type for user
    /// ?1 and the item's key ?2 in its source.
    pub(super) metadata: &'static str,
    key: &'a str,
}

pub(super) fn source(media: &str) -> Source<'_> {
    if let Some(video) = media.strip_prefix("youtube:") {
        Source {
            platforms: "'youtube'",
            metadata: "SELECT 'youtube',title,channel_id,channel_title,'',CASE WHEN broadcast='live' THEN 'live' WHEN broadcast='upcoming' THEN 'upcoming' WHEN is_short=1 THEN 'short' WHEN broadcast='replay' THEN 'live_replay' ELSE 'upload' END FROM youtube_videos WHERE user_id=?1 AND video_id=?2",
            key: video,
        }
    } else if let Some(channel) = media.strip_prefix("twitch:") {
        Source {
            platforms: "'twitch'",
            metadata: "SELECT 'twitch',title,channel_id,display_name,category,'live' FROM twitch_streams WHERE user_id=?1 AND channel_id=?2",
            key: channel,
        }
    } else if let Some(slug) = media.strip_prefix("kick:") {
        Source {
            platforms: "'kick'",
            metadata: "SELECT 'kick',title,slug,slug,category,'live' FROM kick_channels WHERE user_id=?1 AND slug=?2",
            key: slug,
        }
    } else {
        // Library media is the same for every user, so ?1 goes unused.
        Source {
            platforms: "'movies','shows','music'",
            metadata: "SELECT CASE m.kind WHEN 'movie' THEN 'movies' WHEN 'episode' THEN 'shows' ELSE 'music' END,m.title,COALESCE(grandparent.id,parent.id,m.id),COALESCE(grandparent.title,parent.title,m.title),CASE WHEN m.kind='track' THEN COALESCE(parent.title,'') ELSE '' END,m.kind FROM media_cards m LEFT JOIN media_cards parent ON parent.id=m.parent_id LEFT JOIN media_cards grandparent ON grandparent.id=parent.parent_id WHERE m.id=?2 AND m.kind IN ('movie','episode','track')",
            key: media,
        }
    }
}

impl Source<'_> {
    /// Reads `columns` of user ?1's statistics for item ?2.
    pub(super) fn statistic(&self, columns: &str) -> String {
        format!(
            "SELECT {columns} FROM playback_statistics WHERE user_id=?1 AND platform IN ({}) AND media_id=?2",
            self.platforms
        )
    }
}

pub(crate) fn delete_provider(
    tx: &rusqlite::Transaction<'_>,
    user: &str,
    provider: &str,
) -> anyhow::Result<()> {
    tx.execute(
        "DELETE FROM playback_activity WHERE user_id=?1 AND platform=?2",
        params![user, provider],
    )?;
    tx.execute(
        "DELETE FROM playback_statistics WHERE user_id=?1 AND platform=?2",
        params![user, provider],
    )?;
    Ok(())
}

/// What an overview reads: when tracking started, then the activity and the statistics in
/// its range. Each names only the filters asked for, so a key or index finds its rows.
pub(super) struct OverviewReads {
    pub(super) tracking: String,
    pub(super) activity: String,
    pub(super) statistics: String,
    /// What `tracking` binds.
    pub(super) scope: Vec<rusqlite::types::Value>,
    /// What `activity` and `statistics` bind.
    pub(super) bounds: Vec<rusqlite::types::Value>,
}

pub(super) fn overview_reads(
    user: Option<&str>,
    platform: &str,
    cutoff: Option<i64>,
    now: i64,
) -> OverviewReads {
    let mut scope = Vec::<rusqlite::types::Value>::new();
    let mut asked = Vec::new();
    if let Some(user) = user {
        scope.push(user.to_owned().into());
        asked.push(("user_id", scope.len()));
    }
    if platform != "all" {
        scope.push(platform.to_owned().into());
        asked.push(("platform", scope.len()));
    }
    let filtered = |table: &str| {
        let mut conditions = asked
            .iter()
            .map(|(column, at)| format!("{table}.{column}=?{at}"))
            .collect::<Vec<_>>();
        conditions.push(format!("NOT EXISTS (SELECT 1 FROM settings WHERE key='online.'||{table}.platform||'.enabled' AND value='false')"));
        conditions
    };
    let mut bounds = scope.clone();
    let since = cutoff.map(|cutoff| {
        bounds.push(cutoff.into());
        bounds.len()
    });
    bounds.push(now.into());
    let until = bounds.len();
    // YouTube videos count from when they were first played, everything else from the last time.
    const PLAYED: &str =
        "CASE WHEN s.platform='youtube' THEN s.first_played_at ELSE s.last_played_at END";
    let mut activity = filtered("a");
    let mut statistics = filtered("s");
    if let Some(since) = since {
        activity.push(format!("a.bucket_started_at>=?{since}"));
        statistics.push(format!("{PLAYED}>=?{since}"));
    }
    activity.push(format!("a.bucket_started_at<=?{until}"));
    statistics.push(format!("s.last_played_at<=?{until}"));
    OverviewReads {
        tracking: format!(
            "SELECT MIN(a.bucket_started_at) FROM playback_activity a WHERE {}",
            filtered("a").join(" AND ")
        ),
        activity: format!(
            "SELECT a.bucket_started_at,a.platform,a.media_id,a.active_seconds,a.channel_id,a.channel_name,a.user_id FROM playback_activity a WHERE {} ORDER BY a.bucket_started_at",
            activity.join(" AND ")
        ),
        statistics: format!(
            "SELECT s.platform,{PLAYED},s.content_type,COALESCE(y.watched,m.watched,s.completed),s.channel_id,s.category_name
        FROM playback_statistics s LEFT JOIN youtube_state y ON s.platform='youtube' AND y.user_id=s.user_id AND y.video_id=substr(s.media_id,length('youtube:')+1)
        LEFT JOIN media_state m ON m.user_id=s.user_id AND m.media_id=s.media_id
        WHERE {}",
            statistics.join(" AND ")
        ),
        scope,
        bounds,
    }
}

pub(super) fn aggregate(
    db: &rusqlite::Connection,
    user: Option<&str>,
    zone: Tz,
    range: &str,
    platform: &str,
    admin: bool,
    now: DateTime<Utc>,
) -> anyhow::Result<Value> {
    let today = now.with_timezone(&zone).date_naive();
    let days = match range {
        "7d" => Some(7),
        "30d" => Some(30),
        "90d" => Some(90),
        _ => None,
    };
    let start = days.map(|days| today - Duration::days(days - 1));
    let cutoff = range_cutoff(zone, range, now);
    let interval = match range {
        "90d" => "week",
        "all" => "month",
        _ => "day",
    };
    let reads = overview_reads(user, platform, cutoff, now.timestamp());
    let tracking: Option<i64> = db.query_row(
        &reads.tracking,
        rusqlite::params_from_iter(&reads.scope),
        |r| r.get(0),
    )?;
    let mut activity = BTreeMap::<NaiveDate, [f64; 6]>::new();
    let mut rhythm = [[0.0; 6]; 168];
    let mut totals = [0.0; 6];
    let mut active_days = BTreeSet::new();
    let mut channels = HashMap::<(String, String), Channel>::new();
    let mut people = BTreeMap::<String, f64>::new();
    let mut streams = [HashSet::<String>::new(), HashSet::<String>::new()];
    let mut statement = db.prepare(&reads.activity)?;
    let mut rows = statement.query(rusqlite::params_from_iter(&reads.bounds))?;
    while let Some(row) = rows.next()? {
        let timestamp: i64 = row.get(0)?;
        let Some(local) = DateTime::from_timestamp(timestamp, 0).map(|t| t.with_timezone(&zone))
        else {
            continue;
        };
        let date = local.date_naive();
        if start.is_some_and(|start| date < start) || date > today {
            continue;
        }
        let source: String = row.get(1)?;
        let Some(index) = PLATFORMS.iter().position(|p| *p == source) else {
            continue;
        };
        let media: String = row.get(2)?;
        let seconds: f64 = row.get(3)?;
        if seconds <= 0.0 {
            continue;
        }
        totals[index] += seconds;
        active_days.insert(date);
        activity.entry(period(date, interval)).or_default()[index] += seconds;
        rhythm[local.weekday().num_days_from_monday() as usize * 24 + local.hour() as usize]
            [index] += seconds;
        if index == 1 || index == 2 {
            streams[index - 1].insert(media.clone());
        }
        let channel = channels.entry((source, row.get(4)?)).or_default();
        channel.name = row.get(5)?;
        channel.seconds += seconds;
        channel.days.insert(date);
        channel.media.insert(media);
        *people.entry(row.get(6)?).or_default() += seconds;
    }
    let period_days = days.unwrap_or_else(|| {
        active_days
            .first()
            .map(|first| (today - *first).num_days() + 1)
            .unwrap_or(0)
    });
    if let Some(mut cursor) = start
        .or_else(|| active_days.first().copied())
        .map(|day| period(day, interval))
    {
        let end = period(today, interval);
        while cursor <= end {
            activity.entry(cursor).or_default();
            cursor = next_period(cursor, interval);
        }
    }
    let activity: Vec<_> = activity
        .into_iter()
        .map(|(date, seconds)| {
            let mut point = series(&seconds);
            point["periodStart"] = json!(date.to_string());
            point
        })
        .collect();
    let rhythm: Vec<_> = rhythm
        .into_iter()
        .enumerate()
        .map(|(index, seconds)| {
            let mut point = series(&seconds);
            point["weekday"] = json!(index / 24);
            point["hour"] = json!(index % 24);
            point
        })
        .collect();
    let mut top: Vec<_> = channels.into_iter().map(|((source,id),c)|json!({"platform":source,"id":id,"name":c.name,"activeSeconds":c.seconds,"watchedDays":c.days.len(),"contentCount":c.media.len()})).collect();
    top.sort_by(|a, b| {
        b["activeSeconds"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["activeSeconds"].as_f64().unwrap())
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    let mut started = [0; 6];
    let mut completed = [0; 6];
    let mut mix = [0; 3];
    let mut groups: [HashSet<String>; 6] = Default::default();
    let mut albums = HashSet::new();
    let mut statement = db.prepare(&reads.statistics)?;
    let mut rows = statement.query(rusqlite::params_from_iter(&reads.bounds))?;
    while let Some(row) = rows.next()? {
        let Some(date) =
            DateTime::from_timestamp(row.get(1)?, 0).map(|t| t.with_timezone(&zone).date_naive())
        else {
            continue;
        };
        if start.is_some_and(|start| date < start) {
            continue;
        }
        let source: String = row.get(0)?;
        let Some(index) = PLATFORMS.iter().position(|p| *p == source) else {
            continue;
        };
        let kind: String = row.get(2)?;
        if index == 0 && ["live", "upcoming"].contains(&kind.as_str()) {
            continue;
        }
        started[index] += 1;
        groups[index].insert(row.get::<_, String>(4)?);
        if index == 5 {
            albums.insert((row.get::<_, String>(4)?, row.get::<_, String>(5)?));
        }
        if row.get::<_, bool>(3)? {
            completed[index] += 1;
            if index == 0 {
                mix[match kind.as_str() {
                    "short" => 2,
                    "live_replay" => 1,
                    _ => 0,
                }] += 1;
            }
        }
    }
    let mut users = Vec::new();
    if admin {
        for (id, seconds) in people {
            let name: String =
                db.query_row("SELECT username FROM users WHERE id=?1", [&id], |r| {
                    r.get(0)
                })?;
            users.push(json!({"id":id,"username":name,"activeSeconds":seconds}));
        }
        users.sort_by(|a, b| {
            b["activeSeconds"]
                .as_f64()
                .unwrap()
                .total_cmp(&a["activeSeconds"].as_f64().unwrap())
        });
    }
    let total: f64 = totals.iter().sum();
    Ok(
        json!({"range":range,"platform":platform,"timezone":zone.name(),"interval":interval,
        "trackingStartedAt":tracking.and_then(|t|DateTime::from_timestamp(t,0)).map(|t|t.to_rfc3339()),
        "totalActiveSeconds":total,"activeDays":active_days.len(),"periodDays":period_days,
        "averageActiveSecondsPerDay":if active_days.is_empty(){0.0}else{total/active_days.len() as f64},
        "youtubeVideosStarted":started[0],"youtubeVideosWatched":completed[0],"twitchChannelsWatched":streams[0].len(),"kickChannelsWatched":streams[1].len(),
        "moviesStarted":started[3],"moviesWatched":completed[3],"episodesStarted":started[4],"episodesWatched":completed[4],"showsWatched":groups[4].len(),
        "tracksStarted":started[5],"tracksCompleted":completed[5],"artistsListened":groups[5].len(),"albumsListened":albums.len(),
        "activity":activity,"rhythm":rhythm,"platformTotals":PLATFORMS.iter().enumerate().map(|(i,p)|json!({"platform":p,"activeSeconds":totals[i]})).collect::<Vec<_>>(),
        "topChannels":top,"youtubeContentMix":{"uploads":mix[0],"liveReplays":mix[1],"shorts":mix[2]},"users":users}),
    )
}
