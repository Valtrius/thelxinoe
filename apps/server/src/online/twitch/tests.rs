use super::*;
use crate::test_support::{call, fixture};
use axum::{extract::Query, http::StatusCode};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Stub {
    mode: AtomicUsize,
    refreshes: AtomicUsize,
    pages: AtomicUsize,
    profiles: Arc<crate::test_support::FaultControl>,
}
async fn setup() -> (
    tempfile::TempDir,
    AppState,
    String,
    Arc<Stub>,
    tokio::task::JoinHandle<()>,
) {
    let (temp, mut state, cookie) = fixture().await;
    state
        .secrets
        .put(
            &state.db,
            "provider.twitch_client_id".into(),
            b"\"fixtureclient\"",
        )
        .await
        .unwrap();
    let control = Arc::new(Stub {
        mode: AtomicUsize::new(0),
        refreshes: AtomicUsize::new(0),
        pages: AtomicUsize::new(0),
        profiles: Arc::new(crate::test_support::FaultControl::default()),
    });
    let token_control = control.clone();
    let page_control = control.clone();
    let profile_control = control.clone();
    let stub=Router::new()
        .route("/device",post(|axum::Form(form):axum::Form<BTreeMap<String,String>>|async move {
            assert_eq!(form["scopes"],SCOPE);assert_eq!(form["client_id"],"fixtureclient");
            Json(json!({"device_code":"device-secret","user_code":"ABCD","verification_uri":"https://www.twitch.tv/activate","expires_in":600,"interval":5}))
        }))
        .route("/token",post(move|axum::Form(form):axum::Form<BTreeMap<String,String>>|{let control=token_control.clone();async move {
            assert_eq!(form["client_id"],"fixtureclient");assert!(!form.contains_key("client_secret"));
            if form["grant_type"]=="refresh_token" {
                assert_eq!(form["refresh_token"],"refresh-secret");control.refreshes.fetch_add(1,Ordering::SeqCst);
                return (StatusCode::OK,Json(json!({"access_token":"new-access-secret","refresh_token":"new-refresh-secret","expires_in":3600})));
            }
            assert_eq!(form["grant_type"],"urn:ietf:params:oauth:grant-type:device_code");assert_eq!(form["device_code"],"device-secret");
            match control.mode.load(Ordering::SeqCst){
                0=>(StatusCode::BAD_REQUEST,Json(json!({"message":"authorization_pending"}))),
                2=>(StatusCode::BAD_REQUEST,Json(json!({"message":"slow_down"}))),
                3=>(StatusCode::BAD_REQUEST,Json(json!({"message":"access_denied"}))),
                _=>(StatusCode::OK,Json(json!({"access_token":"access-secret","refresh_token":"refresh-secret","expires_in":3600})))
            }
        }}))
        .route("/validate",get(|headers:HeaderMap|async move {
            assert!(matches!(headers["authorization"].to_str().unwrap(),"OAuth access-secret"|"OAuth new-access-secret"));
            Json(json!({"client_id":"fixtureclient","login":"fixtureviewer","user_id":"123","scopes":[SCOPE],"expires_in":3600}))
        }))
        .route("/users",get(move |headers:HeaderMap,axum::extract::RawQuery(query):axum::extract::RawQuery|{let control=profile_control.clone();async move {
            control.profiles.reached().await;
            assert_eq!(headers["client-id"], "fixtureclient");
            let users = url::form_urlencoded::parse(query.as_deref().unwrap_or("").as_bytes())
                .filter(|(key, _)| key == "id")
                .map(|(_, id)| json!({"id":id,"display_name":format!("User {id}"),"profile_image_url":format!("https://static-cdn.jtvnw.net/{id}.png")})).collect::<Vec<_>>();
            Json(json!({"data":users}))
        }}))
        .route("/streams",get(|headers:HeaderMap,Query(query):Query<BTreeMap<String,String>>|async move {
            assert_eq!(headers["client-id"],"fixtureclient");
            assert_eq!(headers["authorization"],"Bearer access-secret");
            let data=if query["user_login"]=="otherchannel" {json!([{"user_id":"77","user_login":"otherchannel","user_name":"OtherChannel","title":"Unfollowed live","game_name":"Art","viewer_count":3,"started_at":"2026-09-19T12:00:00Z","thumbnail_url":"https://static-cdn.jtvnw.net/previews-ttv/live_user_otherchannel-{width}x{height}.jpg"}])} else {json!([])};
            Json(json!({"data":data}))
        }))
        .route("/streams/followed",get(move|headers:HeaderMap,Query(query):Query<BTreeMap<String,String>>|{let c=page_control.clone();async move {
            assert_eq!(headers["client-id"],"fixtureclient");assert_eq!(query["user_id"],"123");
            c.pages.fetch_add(1,Ordering::SeqCst);
            if c.mode.load(Ordering::SeqCst)==4 {return (StatusCode::TOO_MANY_REQUESTS,[("ratelimit-reset",(now()+600).to_string())],Json(json!({"message":"rate limit"})));}
            let after=query["after"].as_str();
            (StatusCode::OK,[("ratelimit-remaining","100".into())],Json(json!({"data":[{"user_id":if after.is_empty(){"42"}else{"43"},"user_login":"fixturechannel","user_name":"Fixture channel","title":"Public live","game_name":"Science","viewer_count":8,"started_at":"2026-09-19T12:00:00Z"}],"pagination":if after.is_empty(){json!({"cursor":"second"})}else{json!({})}})))
        }}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
    let runtime = Arc::get_mut(&mut state.online).unwrap();
    runtime.http = reqwest::Client::new();
    runtime.twitch.auth = format!("http://{address}");
    runtime.twitch.api = format!("http://{address}");
    (temp, state, cookie, control, server)
}
pub(crate) async fn startup_fixture() -> (
    tempfile::TempDir,
    AppState,
    String,
    tokio::task::JoinHandle<()>,
) {
    let (temp, state, cookie, control, server) = setup().await;
    control.mode.store(1, Ordering::SeqCst);
    (temp, state, cookie, server)
}
async fn start_attempt(state: &AppState, cookie: &str) -> Attempt {
    let result = call(
        state,
        "/api/v1/online/twitch/connect",
        "POST",
        json!({}),
        cookie,
    )
    .await;
    assert_eq!(result.0, StatusCode::OK, "{}", result.2);
    assert_eq!(result.2["user_code"], "ABCD");
    assert!(!result.2.to_string().contains("device-secret"));
    assert!(claim_attempt(state).await.unwrap().is_none());
    state
        .db
        .write("test.fixture", |db| {
            db.execute("UPDATE twitch_attempts SET next_poll=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
    claim_attempt(state).await.unwrap().unwrap()
}
async fn ready_sync(state: &AppState) {
    state
        .db
        .write("test.fixture", |db| {
            db.execute("UPDATE twitch_sync SET next_run=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn sync_with_profiles(state: &AppState) {
    if let Some(profiles) = sync_tick(state).await.unwrap() {
        sync_profiles(state, profiles).await.unwrap();
    }
}

#[tokio::test]
async fn first_followed_snapshot_does_not_wait_for_avatars() {
    let (_temp, state, cookie, control, server) = setup().await;
    let attempt = start_attempt(&state, &cookie).await;
    control.mode.store(1, Ordering::SeqCst);
    poll(&state, &attempt).await.unwrap();
    let account = call(&state, "/api/v1/online/twitch", "GET", Value::Null, &cookie)
        .await
        .2;

    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (resume, release) = tokio::sync::oneshot::channel();
    *control.profiles.pause.lock().await = Some((entered, release));
    let worker_state = state.clone();
    let worker = tokio::spawn(async move { run_sync(&worker_state).await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap();
    let feed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let feed = call(
                &state,
                "/api/v1/online/twitch/feed",
                "GET",
                Value::Null,
                &cookie,
            )
            .await
            .2;
            if feed["items"].as_array().unwrap().len() == 2 {
                break feed;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("The followed stream list must appear while avatar requests are still blocked");
    assert_eq!(account["sync"]["in_progress"], true);
    assert!(
        feed["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["profile_image_url"].is_null())
    );
    let account = call(&state, "/api/v1/online/twitch", "GET", Value::Null, &cookie)
        .await
        .2;
    assert_eq!(account["sync"]["in_progress"], false);
    resume.send(()).unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let feed = call(
                &state,
                "/api/v1/online/twitch/feed",
                "GET",
                Value::Null,
                &cookie,
            )
            .await
            .2;
            if feed["items"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["profile_image_url"].is_string())
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    worker.abort();
    server.abort();
}

#[tokio::test]
async fn connected_twitch_avatar_uses_the_user_and_refreshes_existing_connections() {
    let (_temp, state, cookie, control, server) = setup().await;
    let attempt = start_attempt(&state, &cookie).await;
    control.mode.store(1, Ordering::SeqCst);
    poll(&state, &attempt).await.unwrap();
    for _ in 0..2 {
        state.db.write("test.fixture", |db| {
            db.execute("UPDATE online_accounts SET avatar_url=NULL,profile_checked_at=0 WHERE provider='twitch'", [])?;
            Ok(())
        }).await.unwrap();
        ready_sync(&state).await;
        sync_with_profiles(&state).await;
        let account = call(&state, "/api/v1/online/twitch", "GET", Value::Null, &cookie)
            .await
            .2;
        assert_eq!(
            account["account"]["avatar_url"],
            "https://static-cdn.jtvnw.net/123.png"
        );
        assert_eq!(account["account"]["display_name"], "User 123");
    }
    call(
        &state,
        "/api/v1/online/twitch",
        "DELETE",
        Value::Null,
        &cookie,
    )
    .await;
    assert!(
        call(&state, "/api/v1/online/twitch", "GET", Value::Null, &cookie)
            .await
            .2["account"]["avatar_url"]
            .is_null()
    );
    server.abort();
}
#[tokio::test]
async fn device_connection_is_encrypted_session_bound_and_rate_limited() {
    let (_temp, state, cookie, control, server) = setup().await;
    let a = start_attempt(&state, &cookie).await;
    assert!(!String::from_utf8_lossy(&a.device).contains("device-secret"));
    let second = call(
        &state,
        "/api/v1/online/twitch/connect",
        "POST",
        json!({}),
        &cookie,
    )
    .await;
    assert_eq!(second.0, StatusCode::CONFLICT);
    let another = crate::test_support::issue_session(
        &state.db,
        "alice".into(),
        "web".into(),
        "second".into(),
    )
    .await
    .unwrap();
    let status = call(
        &state,
        "/api/v1/online/twitch",
        "GET",
        Value::Null,
        &format!("thelxinoe_session={another}"),
    )
    .await;
    assert!(status.2["pending"].is_null());
    poll(&state, &a).await.unwrap();
    assert!(claim_attempt(&state).await.unwrap().is_none());
    control.mode.store(2, Ordering::SeqCst);
    poll(&state, &a).await.unwrap();
    let interval = state
        .db
        .write("test.fixture", |db| {
            Ok(
                db.query_row("SELECT interval FROM twitch_attempts", [], |r| {
                    r.get::<_, i64>(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(interval, 10);
    control.mode.store(1, Ordering::SeqCst);
    poll(&state, &a).await.unwrap();
    let status = call(&state, "/api/v1/online/twitch", "GET", Value::Null, &cookie).await;
    assert_eq!(status.2["account"]["status"], "connected");
    assert!(status.2["pending"].is_null());
    assert!(!status.2.to_string().contains("secret"));
    let credential = state
        .db
        .write("test.fixture", |db| {
            Ok(db.query_row(
                "SELECT credential FROM online_accounts WHERE provider='twitch'",
                [],
                |r| r.get::<_, Vec<u8>>(0),
            )?)
        })
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&credential).contains("access-secret"));
    poll(&state, &a).await.unwrap(); // Replaying the consumed attempt cannot replace its connection.
    assert!(claim_attempt(&state).await.unwrap().is_none());
    server.abort();
}
#[tokio::test]
async fn disconnect_and_revoked_session_block_late_authorization() {
    let (_temp, state, cookie, control, server) = setup().await;
    let a = start_attempt(&state, &cookie).await;
    control.mode.store(1, Ordering::SeqCst);
    assert_eq!(
        call(
            &state,
            "/api/v1/online/twitch",
            "DELETE",
            json!({}),
            &cookie
        )
        .await
        .0,
        StatusCode::OK
    );
    poll(&state, &a).await.unwrap();
    let status = call(&state, "/api/v1/online/twitch", "GET", Value::Null, &cookie).await;
    assert_eq!(status.2["account"]["status"], "disconnected");
    state
        .db
        .write("test.fixture", |db| {
            db.execute("UPDATE online_accounts SET updated_at=0", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let a = start_attempt(&state, &cookie).await;
    let session = a.session.clone();
    state
        .db
        .write("test.fixture", move |db| {
            db.execute("DELETE FROM sessions WHERE id=?1", [session])?;
            Ok(())
        })
        .await
        .unwrap();
    poll(&state, &a).await.unwrap();
    let count=state.db.write("test.fixture", |db|Ok(db.query_row("SELECT COUNT(*) FROM online_accounts WHERE provider='twitch' AND credential IS NOT NULL",[],|r|r.get::<_,i64>(0))?)).await.unwrap();
    assert_eq!(count, 0);
    server.abort();
}
#[tokio::test]
async fn followed_snapshot_is_private_paginated_and_refreshes_once() {
    let (_temp, state, cookie, control, server) = setup().await;
    control.mode.store(1, Ordering::SeqCst);
    let a = start_attempt(&state, &cookie).await;
    poll(&state, &a).await.unwrap();
    state
        .db
        .write("test.fixture", |db| {
            db.execute(
                "UPDATE online_accounts SET expires_at=0 WHERE provider='twitch'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    sync_with_profiles(&state).await;
    assert_eq!(control.refreshes.load(Ordering::SeqCst), 1);
    let first = call(
        &state,
        "/api/v1/online/twitch/feed",
        "GET",
        Value::Null,
        &cookie,
    )
    .await;
    assert_eq!(first.2["items"].as_array().unwrap().len(), 0);
    ready_sync(&state).await;
    sync_with_profiles(&state).await;
    assert_eq!(control.refreshes.load(Ordering::SeqCst), 1);
    let complete = call(
        &state,
        "/api/v1/online/twitch/feed",
        "GET",
        Value::Null,
        &cookie,
    )
    .await;
    assert_eq!(complete.2["items"].as_array().unwrap().len(), 2);
    let bob =
        crate::test_support::issue_session(&state.db, "bob".into(), "web".into(), "bob".into())
            .await
            .unwrap();
    let bob = format!("thelxinoe_session={bob}");
    let other = call(
        &state,
        "/api/v1/online/twitch/feed",
        "GET",
        Value::Null,
        &bob,
    )
    .await;
    assert_eq!(other.2["items"].as_array().unwrap().len(), 0);
    assert_eq!(
        call(
            &state,
            "/api/v1/admin/online/twitch",
            "PUT",
            json!({"client_id":"replacement"}),
            &bob
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    control.mode.store(4, Ordering::SeqCst);
    ready_sync(&state).await;
    sync_with_profiles(&state).await;
    let next = state
        .db
        .write("test.fixture", |db| {
            Ok(db.query_row("SELECT next_run FROM twitch_sync", [], |r| {
                r.get::<_, i64>(0)
            })?)
        })
        .await
        .unwrap();
    assert!(next >= now() + 590);
    let pages = control.pages.load(Ordering::SeqCst);
    sync_with_profiles(&state).await;
    assert_eq!(control.pages.load(Ordering::SeqCst), pages);
    call(
        &state,
        "/api/v1/online/twitch",
        "DELETE",
        json!({}),
        &cookie,
    )
    .await;
    assert_eq!(
        call(
            &state,
            "/api/v1/online/twitch/feed",
            "GET",
            Value::Null,
            &cookie
        )
        .await
        .2["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    call(
        &state,
        "/api/v1/online/twitch/data",
        "DELETE",
        json!({}),
        &cookie,
    )
    .await;
    assert_eq!(
        call(
            &state,
            "/api/v1/online/twitch/feed",
            "GET",
            Value::Null,
            &cookie
        )
        .await
        .2["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    server.abort();
}

#[test]
fn channel_logins_come_from_names_and_twitch_urls() {
    for input in [
        "OtherChannel",
        " otherchannel ",
        "https://www.twitch.tv/otherchannel",
        "https://twitch.tv/OtherChannel/",
        "https://m.twitch.tv/otherchannel?sr=a#chat",
        "twitch.tv/otherchannel",
    ] {
        assert_eq!(login(input).unwrap(), "otherchannel", "{input}");
    }
    for input in [
        "",
        "other channel",
        "https://kick.com/otherchannel",
        "http://www.twitch.tv/otherchannel",
        "https://www.twitch.tv/otherchannel/videos",
        "https://user@www.twitch.tv/otherchannel",
        "https://www.twitch.tv:8443/otherchannel",
        "a_name_much_longer_than_twitch_allows",
    ] {
        assert!(login(input).is_err(), "{input}");
    }
}

async fn feed_logins(state: &AppState, cookie: &str) -> Vec<String> {
    call(
        state,
        "/api/v1/online/twitch/feed",
        "GET",
        Value::Null,
        cookie,
    )
    .await
    .2["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["login"].as_str().unwrap().to_owned())
        .collect()
}

async fn complete_sync(state: &AppState) {
    for _ in 0..2 {
        ready_sync(state).await;
        sync_with_profiles(state).await;
    }
}

#[tokio::test]
async fn unfollowed_channels_play_until_the_followed_snapshot_outlives_them() {
    let (_temp, state, cookie, control, server) = setup().await;
    let watch = |channel: &'static str| {
        let (state, cookie) = (state.clone(), cookie.clone());
        async move {
            call(
                &state,
                "/api/v1/online/twitch/channels",
                "POST",
                json!({ "channel": channel }),
                &cookie,
            )
            .await
        }
    };
    assert_eq!(watch("otherchannel").await.0, StatusCode::BAD_REQUEST);
    control.mode.store(1, Ordering::SeqCst);
    let a = start_attempt(&state, &cookie).await;
    poll(&state, &a).await.unwrap();

    let watched = watch("https://www.twitch.tv/OtherChannel").await;
    assert_eq!(watched.0, StatusCode::OK, "{}", watched.2);
    assert_eq!(watched.2["id"], "77");
    assert_eq!(watched.2["login"], "otherchannel");
    assert_eq!(
        watched.2["thumbnail_url"],
        "https://static-cdn.jtvnw.net/previews-ttv/live_user_otherchannel-640x360.jpg"
    );
    assert_eq!(
        watched.2["profile_image_url"],
        "https://static-cdn.jtvnw.net/77.png"
    );
    assert_eq!(watch("offlinechannel").await.0, StatusCode::CONFLICT);
    assert_eq!(
        watch("https://kick.com/otherchannel").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(feed_logins(&state, &cookie).await, ["otherchannel"]);
    let bob =
        crate::test_support::issue_session(&state.db, "bob".into(), "web".into(), "bob".into())
            .await
            .unwrap();
    let bob = format!("thelxinoe_session={bob}");
    assert!(feed_logins(&state, &bob).await.is_empty());

    // A fresh watch survives the followed snapshot so its playback can start.
    complete_sync(&state).await;
    assert!(
        feed_logins(&state, &cookie)
            .await
            .contains(&"otherchannel".into())
    );

    // Once started, playback keeps it.
    state.db.write("test.fixture", |db| {
        db.execute("UPDATE twitch_streams SET snapshot='watch:0' WHERE channel_id='77'", [])?;
        db.execute("INSERT INTO live_media VALUES ('twitch:77','Unfollowed live')", [])?;
        db.execute("INSERT INTO playback_sessions(id,user_id,auth_session_id,generation,edition,state,mode,options,duration,created_at,updated_at,live_media_id,streaming) SELECT 'watching',user_id,id,'g','live','playing','transcode','{}',0,?1,?1,'twitch:77',1 FROM sessions WHERE user_id='alice' LIMIT 1", [now()])?;
        Ok(())
    }).await.unwrap();
    complete_sync(&state).await;
    assert!(
        feed_logins(&state, &cookie)
            .await
            .contains(&"otherchannel".into())
    );

    // Without playback, the next followed snapshot drops it.
    state
        .db
        .write("test.fixture", |db| {
            db.execute(
                "UPDATE playback_sessions SET state='stopped' WHERE id='watching'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    complete_sync(&state).await;
    assert!(
        !feed_logins(&state, &cookie)
            .await
            .contains(&"otherchannel".into())
    );
    server.abort();
}

#[tokio::test]
async fn a_feed_page_holds_the_next_most_watched_streams() {
    let (_temp, state, cookie) = fixture().await;
    state
        .db
        .write("test.fixture", |db| {
            for (login, viewers) in [("small", 1), ("large", 30), ("b", 20), ("a", 20)] {
                db.execute(
                    "INSERT INTO twitch_streams(user_id,channel_id,login,display_name,title,category,viewers,started_at,thumbnail_url,snapshot,active) VALUES ('alice',?1,?1,?1,'','',?2,'','','s',1)",
                    params![login, viewers],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let mut pages = Vec::new();
    for query in ["", "?limit=2", "?limit=2&offset=2"] {
        let path = format!("/api/v1/online/twitch/feed{query}");
        let feed = call(&state, &path, "GET", Value::Null, &cookie).await.2;
        assert_eq!(feed["total"], 4);
        pages.push(
            feed["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["login"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(pages[0], ["large", "a", "b", "small"]);
    assert_eq!(pages[1], ["large", "a"]);
    assert_eq!(pages[2], ["b", "small"]);
}
