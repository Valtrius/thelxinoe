use super::*;
use crate::controller::scripted::{lost, refusal};
use crate::test_support::{call, fixture};
use axum::http::StatusCode;
use chrono::Timelike;

async fn interrupted_activation(
    state: &AppState,
    cookie: &str,
) -> (String, thelxinoe_jobs::Queue, thelxinoe_jobs::Job) {
    let service = owned(state, "notify").await;
    let key = id();
    let insert = key.clone();
    state.db.write("test.interrupted_activation",move |db| {
        db.execute("INSERT INTO service_updates(id,service_id,actor_id,state,created_at,updated_at,automatic,candidate) VALUES (?1,?2,'alice','ready',1,1,0,'repository@new')",params![insert,service])?;
        Ok(())
    }).await.unwrap();
    let queued = call(
        state,
        &format!("/api/v1/admin/service-updates/{key}/activate"),
        "POST",
        json!({}),
        cookie,
    )
    .await;
    assert_eq!(queued.0, StatusCode::OK, "{}", queued.2);
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    queue.claim_services().await.unwrap().unwrap();
    queue.recover().await.unwrap();
    let resumed = queue.claim_services().await.unwrap().unwrap();
    (key, queue, resumed)
}

async fn unrelated_playback(state: &AppState, temp: &std::path::Path, cookie: &str) -> String {
    let file = temp.join("unrelated.mp4");
    std::fs::write(&file, b"unrelated playback fixture").unwrap();
    let file = file.canonicalize().unwrap();
    let meta = std::fs::metadata(&file).unwrap();
    let modified = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos()
        .to_string();
    state.db.write("test.update_playback",move |db| {
        db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('other-root','Other','movies',?1)",[file.parent().unwrap().to_string_lossy()])?;
        db.execute("INSERT INTO media(id,root_id,kind,evidence_key,title,created_at) VALUES ('other','other-root','movie','other','Other',1)",[])?;
        db.execute("INSERT INTO media_files(id,root_id,path,generation,size,modified,fingerprint,probe,ownership,scanned_at) VALUES ('other','other-root',?1,'first',?2,?3,'1',?4,'unmanaged',1)",params![file.to_string_lossy(),meta.len() as i64,modified,json!({"format":{"duration":"120"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264"}]}).to_string()])?;
        db.execute("INSERT INTO media_sources VALUES ('other','other')",[])?;
        Ok(())
    }).await.unwrap();
    let playback = call(
        state,
        "/api/v1/playback",
        "POST",
        playback_request(),
        cookie,
    )
    .await;
    assert_eq!(playback.0, StatusCode::OK, "{}", playback.2);
    playback.2["id"].as_str().unwrap().into()
}

fn playback_request() -> Value {
    json!({"media_id":"other","options":{"quality":"auto","capabilities":{"containers":["mp4"],"video":["h264"],"audio":[],"hls":false}}})
}

#[tokio::test]
async fn resumed_activation_releases_orphaned_rollback_for_playback_and_public_recovery() {
    let (temp, state, cookie) = fixture().await;
    let (key, queue, job) = interrupted_activation(&state, &cookie).await;
    let playback = unrelated_playback(&state, temp.path(), &cookie).await;
    state.managers.docker.lock().unwrap().insert("stack/updates".into(),json!({"items":[{"id":key,"stage":"rollback-activating","candidate":"repository@new","operation_active":false}]}));
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), run_job(&state, &job))
            .await
            .expect("an orphaned rollback must not retain the playback lease")
            .unwrap()
    );
    queue.finish(&job, None).await.unwrap();
    assert_eq!(
        storage::list(&state.db).await.unwrap()["items"][0]["state"],
        "recovery-required"
    );
    let path = format!("/api/v1/playback/{playback}/progress");
    let progress = call(
        &state,
        &path,
        "POST",
        json!({"sequence":1,"position":1,"state":"playing"}),
        &cookie,
    );
    let create = call(
        &state,
        "/api/v1/playback",
        "POST",
        playback_request(),
        &cookie,
    );
    let (progress, create) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        tokio::join!(progress, create)
    })
    .await
    .expect("unrelated playback must proceed after orphan detection");
    assert_eq!(progress.0, StatusCode::OK, "{}", progress.2);
    assert_eq!(create.0, StatusCode::OK, "{}", create.2);
    let recover = call(
        &state,
        &format!("/api/v1/admin/service-updates/{key}/recover"),
        "POST",
        json!({}),
        &cookie,
    )
    .await;
    assert_eq!(recover.0, StatusCode::OK, "{}", recover.2);
    state.managers.docker.lock().unwrap().extend([
        (
            format!("stack/updates/{key}/recover"),
            json!({"id":key,"stage":"rolled-back"}),
        ),
        (
            "stack/updates".into(),
            json!({"items":[{"id":key,"stage":"rolled-back","operation_active":false}]}),
        ),
    ]);
    let recovery_job = queue.claim_services().await.unwrap().unwrap();
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_secs(2),
            run_job(&state, &recovery_job)
        )
        .await
        .expect("public recovery must acquire the released service guard")
        .unwrap()
    );
    assert_eq!(
        storage::list(&state.db).await.unwrap()["items"][0]["state"],
        "rolled-back"
    );
}

#[tokio::test]
async fn resumed_activation_protects_playback_while_rollback_ownership_is_live_or_unknown() {
    for ownership in [json!(true), Value::Null] {
        let (temp, state, cookie) = fixture().await;
        let (key, _queue, job) = interrupted_activation(&state, &cookie).await;
        let playback = unrelated_playback(&state, temp.path(), &cookie).await;
        state.managers.docker.lock().unwrap().insert(
            "stack/updates".into(),
            json!({"items":[{"id":key,"stage":"rollback-copying","operation_active":ownership}]}),
        );
        let worker_state = state.clone();
        let worker = tokio::spawn(async move { run_job(&worker_state, &job).await });
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                if storage::list(&state.db).await.unwrap()["items"][0]["state"]
                    == "rollback-copying"
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let path = format!("/api/v1/playback/{playback}/progress");
        let mut progress = Box::pin(call(
            &state,
            &path,
            "POST",
            json!({"sequence":1,"position":1,"state":"playing"}),
            &cookie,
        ));
        let mut create = Box::pin(call(
            &state,
            "/api/v1/playback",
            "POST",
            playback_request(),
            &cookie,
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut progress)
                .await
                .is_err()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut create)
                .await
                .is_err()
        );
        assert!(!worker.is_finished());
        state.managers.docker.lock().unwrap().insert(
            "stack/updates".into(),
            json!({"items":[{"id":key,"stage":"rolled-back","operation_active":false}]}),
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(3), worker)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
        );
        let (progress, create) = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            tokio::join!(progress, create)
        })
        .await
        .unwrap();
        assert_eq!(progress.0, StatusCode::OK, "{}", progress.2);
        assert_eq!(create.0, StatusCode::OK, "{}", create.2);
    }
}

// Browser fixtures do not exercise discovery persistence. A new candidate with
// missing metadata must clear the previous version/link, including after an outage.
#[tokio::test]
async fn discovery_keeps_release_metadata_bound_to_its_candidate() {
    let (_temp, state, cookie) = fixture().await;
    owned(&state, "notify").await;
    for (image, labels, expected_version) in [
        (
            Some("repository@new"),
            json!({"org.opencontainers.image.version":"6.4.4.10685-ls318"}),
            Some("6.4.4.10685"),
        ),
        (Some("repository@newer"), Value::Null, None),
        (None, Value::Null, None),
    ] {
        state.managers.docker.lock().unwrap().insert(
            "stack/releases".into(),
            json!({"items":[{"kind":"radarr","image":image,"labels":labels}]}),
        );
        let response = call(
            &state,
            "/api/v1/admin/service-updates/check",
            "POST",
            json!({}),
            &cookie,
        )
        .await;
        assert_eq!(response.0, StatusCode::OK, "{}", response.2);
        let response = call(
            &state,
            "/api/v1/admin/service-updates",
            "GET",
            Value::Null,
            &cookie,
        )
        .await;
        assert_eq!(response.0, StatusCode::OK);
        let policy = &response.2["policies"][0];
        assert_eq!(policy["candidate"].as_str(), image);
        assert_eq!(policy["release"]["version"].as_str(), expected_version);
        if expected_version.is_none() {
            assert!(policy["release"].is_null());
        }
    }
}

async fn owned(state: &AppState, mode: &str) -> String {
    let key = id();
    let insert = key.clone();
    let mode = mode.to_owned();
    // Keep the window several hours away even if this test crosses an hour.
    let start = (chrono::Utc::now().hour() + 6) % 24;
    let end = (start + 1) % 24;
    state.db.write("test.update_fixture", move |db| {
        db.execute("UPDATE users SET role='admin' WHERE id='alice'", [])?;
        db.execute("INSERT INTO stack_provisions(id,kind,actor_id,host_port,credential,state,container_id,service_id,created_at,updated_at) VALUES (?1,'radarr','alice',17878,X'01','complete','old','integration',1,1)", [&insert])?;
        db.execute("INSERT INTO service_update_policy(service_id,policy,window_start,window_end) VALUES (?1,?2,?3,?4)", params![insert,mode,start,end])?;
        Ok(())
    }).await.unwrap();
    state.managers.docker.lock().unwrap().extend([
        (
            "stack".into(),
            json!({"items":[{"id":key,"kind":"radarr","image":"repository@old"}]}),
        ),
        (
            "stack/releases".into(),
            json!({"items":[{"kind":"radarr","image":"repository@new"}]}),
        ),
    ]);
    assert!(
        !crate::timezones::in_server_window(state, start, end)
            .await
            .unwrap()
    );
    key
}

async fn allow_maintenance_now(state: &AppState) {
    let hour = chrono::Utc::now().hour();
    let start = (hour + 23) % 24;
    let end = (hour + 2) % 24;
    state
        .db
        .write("test.allow_maintenance", move |db| {
            db.execute(
                "UPDATE service_update_policy SET window_start=?1,window_end=?2",
                params![start, end],
            )?;
            db.execute(
                "INSERT INTO settings(key,value) VALUES ('product.policy',?1)",
                [json!({"policy":"notify","window_start":start,"window_end":end}).to_string()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn notify_and_inherited_notify_discover_without_installing_and_observe_check_interval() {
    for mode in ["notify", "inherit"] {
        let (_temp, state, _cookie) = fixture().await;
        owned(&state, mode).await;
        allow_maintenance_now(&state).await;
        check_releases(&state, false).await.unwrap();
        schedule_updates(&state).await.unwrap();
        let value = storage::list(&state.db).await.unwrap();
        assert_eq!(value["policies"][0]["candidate"], "repository@new");
        assert!(value["policies"][0]["checked_at"].as_i64().unwrap() > 0);
        assert_eq!(value["items"], json!([]));
        state.managers.docker.lock().unwrap().insert(
            "stack/releases".into(),
            json!({"items":[{"kind":"radarr","image":"repository@newer"}]}),
        );
        check_releases(&state, false).await.unwrap();
        assert_eq!(
            storage::list(&state.db).await.unwrap()["policies"][0]["candidate"],
            "repository@new"
        );
        state
            .db
            .write("test.check_due", |db| {
                db.execute(
                    "UPDATE service_update_policy SET checked_at=?1",
                    [now() - 21601],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        check_releases(&state, false).await.unwrap();
        assert_eq!(
            storage::list(&state.db).await.unwrap()["policies"][0]["candidate"],
            "repository@newer"
        );
    }
}

#[tokio::test]
async fn automatic_updates_wait_for_the_server_window_backup_attempt() {
    let (_temp, state, _cookie) = fixture().await;
    owned(&state, "automatic").await;
    allow_maintenance_now(&state).await;
    check_releases(&state, false).await.unwrap();
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    state.db.write("test.automatic_backups", |db| {
        db.execute("INSERT INTO settings VALUES ('backups.policy','{\"policy\":\"automatic\",\"retain\":7}')",[])?;
        Ok(())
    }).await.unwrap();
    state
        .secrets
        .put(
            &state.db,
            "backups.passphrase".into(),
            b"automatic backup fixture",
        )
        .await
        .unwrap();
    schedule_updates(&state).await.unwrap();
    assert!(queue.claim_services().await.unwrap().is_none());
    let policy = crate::product::configured_policy(&state).await.unwrap();
    let window = crate::timezones::opened_server_window(
        &state,
        policy.window_start.into(),
        policy.window_end.into(),
    )
    .await
    .unwrap()
    .unwrap();
    state.db.write("test.backup_attempted", move |db| {
        db.execute("INSERT INTO settings VALUES ('backups.automatic',?1)",[json!({"window":window.to_string(),"id":id(),"state":"failed","since":now(),"updated_at":now(),"error":"fixture"}).to_string()])?;
        Ok(())
    }).await.unwrap();
    // A failed backup still releases the window's updates.
    schedule_updates(&state).await.unwrap();
    assert!(queue.claim_services().await.unwrap().is_some());
}

#[tokio::test]
async fn automatic_scheduling_uses_cached_discovery_at_window_open_and_worker_rechecks_policy() {
    let (_temp, state, _cookie) = fixture().await;
    let service = owned(&state, "automatic").await;
    check_releases(&state, false).await.unwrap();
    schedule_updates(&state).await.unwrap();
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    assert!(queue.claim_services().await.unwrap().is_none());
    let open_window = || {
        let hour = chrono::Utc::now().hour();
        ((hour + 23) % 24, (hour + 2) % 24)
    };
    let (start, end) = open_window();
    state
        .db
        .write("test.open_window", move |db| {
            db.execute(
                "UPDATE service_update_policy SET window_start=?1,window_end=?2",
                params![start, end],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    // No new registry scan is due. The minute scheduler uses the cached image.
    schedule_updates(&state).await.unwrap();
    let job = queue.claim_services().await.unwrap().unwrap();
    let start = (chrono::Utc::now().hour() + 6) % 24;
    let end = (start + 1) % 24;
    state
        .db
        .write("test.close_window", move |db| {
            db.execute(
                "UPDATE service_update_policy SET window_start=?1,window_end=?2",
                params![start, end],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(!run_job(&state, &job).await.unwrap());
    let value = storage::list(&state.db).await.unwrap();
    assert_eq!(value["items"][0]["state"], "queued");
    assert!(
        value["items"][0]["error"]
            .as_str()
            .unwrap()
            .contains("maintenance window")
    );
    progress(
        &state,
        job.payload["id"].as_str().unwrap(),
        "ready",
        Some("repository@new".into()),
        None,
    )
    .await
    .unwrap();
    let (start, end) = open_window();
    state
        .db
        .write("test.reopen_window", move |db| {
            db.execute(
                "UPDATE service_update_policy SET window_start=?1,window_end=?2",
                params![start, end],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    check_releases(&state, true).await.unwrap();
    schedule_updates(&state).await.unwrap();
    assert_eq!(
        storage::list(&state.db).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        enqueue(&state, &service, Some("alice".into()))
            .await
            .is_err()
    );
    // Failed automatic candidates must not be retried every minute.
    progress(
        &state,
        job.payload["id"].as_str().unwrap(),
        "blocked",
        None,
        Some("Failed preflight".into()),
    )
    .await
    .unwrap();
    schedule_updates(&state).await.unwrap();
    assert_eq!(
        storage::list(&state.db).await.unwrap()["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Administrators can still explicitly retry the same image.
    assert!(
        enqueue(&state, &service, Some("alice".into()))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn preflight_sends_the_discovered_image_and_the_persisted_trigger() {
    for automatic in [false, true] {
        for installed in ["repository@old", "repository@new"] {
            let (_temp, state, _cookie) = fixture().await;
            let service = owned(&state, "notify").await;
            check_releases(&state, false).await.unwrap();
            let actor = if automatic {
                None
            } else {
                Some("alice".into())
            };
            let key = enqueue(&state, &service, actor).await.unwrap();
            state.managers.docker.lock().unwrap().extend([
                (
                    "stack".into(),
                    json!({"items":[{"id":service,"kind":"radarr","image":installed,"existence":"present","phase":"active","drift":false,"running":false}]}),
                ),
                ("stack/updates".into(), json!({ "items": [] })),
                (format!("stack/{service}/preflight"), json!({})),
            ]);
            // The fixed fake controller never journals the attempt, so only the request matters.
            let _ = run_locked(&state, &key, "preflight").await;
            let calls = state.managers.docker.lock().unwrap();
            let body = &calls[&format!("posted/stack/{service}/preflight")];
            assert_eq!(body["candidate"], "repository@new");
            assert_eq!(body["automatic"], automatic);
        }
    }
}

/// A manual attempt at an idle service, with its claimed job and the controller's stack.
async fn submitted(state: &AppState) -> (String, String, thelxinoe_jobs::Job) {
    let service = owned(state, "notify").await;
    check_releases(state, false).await.unwrap();
    state
        .db
        .write("test.admin", |db| {
            db.execute("UPDATE users SET role='admin' WHERE id='alice'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let key = enqueue(state, &service, Some("alice".into()))
        .await
        .unwrap();
    state.managers.docker.lock().unwrap().extend([
        (
            "stack".into(),
            json!({"items":[{"id":service,"kind":"radarr","image":"repository@old","existence":"present","phase":"active","drift":false,"running":false}]}),
        ),
        ("stack/updates".into(), json!({ "items": [] })),
    ]);
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    let job = queue.claim_services().await.unwrap().unwrap();
    (service, key, job)
}

#[tokio::test]
async fn a_busy_controller_leaves_the_attempt_queued_instead_of_failing_it() {
    let (_temp, state, _cookie) = fixture().await;
    let (service, _, job) = submitted(&state).await;
    state.managers.docker.lock().unwrap().insert(
        format!("stack/{service}/preflight"),
        refusal(StatusCode::LOCKED, "Another Docker operation is active"),
    );
    assert!(!run_job(&state, &job).await.unwrap());
    let item = storage::list(&state.db).await.unwrap()["items"][0].clone();
    assert_eq!(item["state"], "queued");
    assert_eq!(item["error"], "Another Docker operation is active");
}

#[tokio::test]
async fn a_lost_reply_is_settled_by_the_journal_and_never_submitted_twice() {
    let (_temp, state, _cookie) = fixture().await;
    let (service, key, job) = submitted(&state).await;
    let submission = format!("stack/{service}/preflight");
    let script = |path: &str, value: Value| {
        state
            .managers
            .docker
            .lock()
            .unwrap()
            .insert(path.into(), value)
    };
    script(&submission, lost());
    assert!(!run_job(&state, &job).await.unwrap());
    let item = storage::list(&state.db).await.unwrap()["items"][0].clone();
    assert_eq!(item["state"], "submitting");
    assert!(item["error"].is_string());
    // The controller had accepted it; a second submission would now be refused.
    script(
        &submission,
        refusal(StatusCode::CONFLICT, "Already updating"),
    );
    script("stack/updates", lost());
    assert!(!run_job(&state, &job).await.unwrap());
    script(
        "stack/updates",
        json!({"items":[{"id":key,"stage":"ready","candidate":"repository@new","operation_active":false}]}),
    );
    assert!(run_job(&state, &job).await.unwrap());
    let item = storage::list(&state.db).await.unwrap()["items"][0].clone();
    assert_eq!(item["state"], "ready");
    assert!(item["error"].is_null());
}

#[tokio::test]
async fn a_finished_preflight_queues_its_activation_only_when_the_policy_allows_it() {
    for (mode, stage, activated) in [
        ("automatic", "ready", true),
        ("automatic", "blocked", false),
        ("notify", "ready", false),
    ] {
        let (_temp, state, _cookie) = fixture().await;
        let (service, key, job) = submitted(&state).await;
        allow_maintenance_now(&state).await;
        state
            .db
            .write("test.policy_mode", move |db| {
                db.execute("UPDATE service_update_policy SET policy=?1", [mode])?;
                Ok(())
            })
            .await
            .unwrap();
        state.managers.docker.lock().unwrap().extend([
            (format!("stack/{service}/preflight"), json!({})),
            (
                "stack/updates".into(),
                json!({"items":[{"id":key,"stage":stage,"candidate":"repository@new","operation_active":false}]}),
            ),
        ]);
        assert!(run_job(&state, &job).await.unwrap());
        let queue = thelxinoe_jobs::Queue(state.db.clone());
        queue.finish(&job, None).await.unwrap();
        let next = queue.claim_services().await.unwrap();
        assert_eq!(
            next.map(|job| job.payload["action"].clone()),
            activated.then(|| json!("activate")),
            "{mode} {stage}"
        );
    }
}

#[tokio::test]
async fn an_automatic_attempt_says_why_its_service_is_not_idle() {
    let (_temp, state, _cookie) = fixture().await;
    owned(&state, "automatic").await;
    allow_maintenance_now(&state).await;
    check_releases(&state, false).await.unwrap();
    schedule_updates(&state).await.unwrap();
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    let job = queue.claim_services().await.unwrap().unwrap();
    assert!(!run_job(&state, &job).await.unwrap());
    let value = storage::list(&state.db).await.unwrap();
    assert_eq!(value["items"][0]["state"], "queued");
    let reason = value["items"][0]["error"].as_str().unwrap();
    assert!(
        reason
            .strip_prefix("Waiting for an idle service: ")
            .is_some_and(|why| !why.is_empty()),
        "{reason}"
    );
}

// A registry outage at window open must not hold an image back until a newer one appears.
#[tokio::test]
async fn automatic_attempts_retry_unverified_candidates_in_a_later_window_only() {
    let (_temp, state, _cookie) = fixture().await;
    owned(&state, "automatic").await;
    allow_maintenance_now(&state).await;
    check_releases(&state, false).await.unwrap();
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    schedule_updates(&state).await.unwrap();
    let mut job = queue.claim_services().await.unwrap().unwrap();
    let mut verdicts = Vec::new();
    for (classification, retried) in [("unable-to-verify", true), ("incompatible", false)] {
        let key = job.payload["id"].as_str().unwrap().to_owned();
        progress(
            &state,
            &key,
            "blocked",
            None,
            Some("Image registry rate limit exceeded".into()),
        )
        .await
        .unwrap();
        queue.finish(&job, None).await.unwrap();
        verdicts.push(json!({"id":key,"stage":"blocked","classification":classification}));
        state
            .managers
            .docker
            .lock()
            .unwrap()
            .insert("stack/updates".into(), json!({ "items": verdicts }));
        schedule_updates(&state).await.unwrap();
        assert!(queue.claim_services().await.unwrap().is_none());
        state
            .db
            .write("test.later_window", |db| {
                db.execute(
                    "UPDATE service_updates SET updated_at=updated_at-?1",
                    [UNVERIFIED_RETRY],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        schedule_updates(&state).await.unwrap();
        match queue.claim_services().await.unwrap() {
            Some(retry) => job = retry,
            None => assert!(!retried, "{classification}"),
        }
    }
}

// The controller refused this preflight before it journaled anything.
#[tokio::test]
async fn recovering_an_attempt_the_controller_never_journaled_settles_it() {
    let (_temp, state, cookie) = fixture().await;
    let service = owned(&state, "notify").await;
    let key = id();
    let insert = key.clone();
    state.db.write("test.refused_preflight", move |db| {
        db.execute("INSERT INTO service_updates(id,service_id,state,error,created_at,updated_at,automatic,candidate) VALUES (?1,?2,'blocked','Could not resolve the current service image',1,1,1,'repository@new')", params![insert, service])?;
        Ok(())
    }).await.unwrap();
    state
        .managers
        .docker
        .lock()
        .unwrap()
        .insert("stack/updates".into(), json!({"items":[]}));
    let recover = call(
        &state,
        &format!("/api/v1/admin/service-updates/{key}/recover"),
        "POST",
        json!({}),
        &cookie,
    )
    .await;
    assert_eq!(recover.0, StatusCode::OK, "{}", recover.2);
    let queue = thelxinoe_jobs::Queue(state.db.clone());
    let job = queue.claim_services().await.unwrap().unwrap();
    assert!(run_job(&state, &job).await.unwrap());
    let value = storage::list(&state.db).await.unwrap();
    assert_eq!(value["items"][0]["state"], "rolled-back");
    assert!(value["items"][0]["error"].is_null());
}

#[tokio::test]
async fn matching_images_do_not_queue_updates_and_missing_releases_surface_errors() {
    let (_temp, state, _cookie) = fixture().await;
    owned(&state, "automatic").await;
    allow_maintenance_now(&state).await;
    state.managers.docker.lock().unwrap().insert(
        "stack/releases".into(),
        json!({"items":[{"kind":"radarr","image":"repository@old"}]}),
    );
    check_releases(&state, false).await.unwrap();
    schedule_updates(&state).await.unwrap();
    assert_eq!(storage::list(&state.db).await.unwrap()["items"], json!([]));
    state.managers.docker.lock().unwrap().insert(
        "stack/releases".into(),
        json!({"items":[{"kind":"radarr","image":null}]}),
    );
    check_releases(&state, true).await.unwrap();
    schedule_updates(&state).await.unwrap();
    let value = storage::list(&state.db).await.unwrap();
    assert!(value["policies"][0]["candidate"].is_null());
    assert_eq!(
        value["policies"][0]["error"],
        "Stable release discovery unavailable"
    );
    assert_eq!(value["items"], json!([]));
}

#[tokio::test]
async fn server_and_service_update_policies_reject_manual_and_accept_notify() {
    let (_temp, state, cookie) = fixture().await;
    let key = owned(&state, "notify").await;
    for path in [
        "/api/v1/admin/product-update/policy".to_owned(),
        format!("/api/v1/admin/service-updates/policy/{key}"),
    ] {
        for (mode, status) in [
            ("manual", StatusCode::BAD_REQUEST),
            ("notify", StatusCode::OK),
            ("automatic", StatusCode::OK),
        ] {
            let response = call(
                &state,
                &path,
                "POST",
                json!({"policy":mode,"window_start":3,"window_end":5}),
                &cookie,
            )
            .await;
            assert_eq!(response.0, status, "{}", response.2);
        }
    }
}

// An attempt the controller is activating owns its service until it finishes, whatever
// stage it reports, so no second update can start beside it.
#[tokio::test]
async fn an_update_in_any_unfinished_stage_blocks_another() {
    let (_temp, state, _cookie) = fixture().await;
    let service = owned(&state, "notify").await;
    for (stage, blocks) in [
        ("replacement-created", true),
        ("creating-replacement", true),
        ("ready", true),
        ("runtime-failure", false),
        ("committed", false),
    ] {
        let (insert, existing) = (service.clone(), id());
        state.db.write("test.stage", move |db| {
            db.execute("DELETE FROM service_updates", [])?;
            db.execute("INSERT INTO service_updates(id,service_id,actor_id,state,created_at,updated_at,automatic) VALUES (?1,?2,'alice',?3,1,1,0)",params![existing,insert,stage])?;
            Ok(())
        }).await.unwrap();
        let started = storage::enqueue(service.clone(), id(), &state.db, None)
            .await
            .unwrap();
        assert_eq!(started, !blocks, "{stage}");
    }
}

#[tokio::test]
async fn each_job_keeps_the_trigger_it_was_queued_with() {
    let (_temp, state, cookie) = fixture().await;
    state.db.write("test.jobs", |db| {
        db.execute("UPDATE users SET role='admin' WHERE id='alice'", [])?;
        db.execute("INSERT INTO stack_provisions(id,kind,actor_id,state,created_at,updated_at) VALUES ('provision','recyclarr','alice','complete',1,1)", [])?;
        Ok(())
    }).await.unwrap();
    assert!(
        storage::enqueue("provision".into(), "update".into(), &state.db, None)
            .await
            .unwrap()
    );
    state.db.write("test.jobs", |db| {
        db.execute("UPDATE service_updates SET state='ready' WHERE id='update'", [])?;
        // An attempt queued before jobs recorded their trigger has none to show.
        db.execute("INSERT INTO jobs(id,kind,subject,payload,state,available_at,created_at) VALUES ('unrecorded','service.update','update','{\"id\":\"update\",\"action\":\"recover\"}','complete',1,1)", [])?;
        Ok(())
    }).await.unwrap();
    assert!(
        storage::queue_action(
            &state.db,
            "update".into(),
            "activate".into(),
            Some("alice".into())
        )
        .await
        .unwrap()
    );

    let (status, _, page) = call(&state, "/api/v1/admin/jobs", "GET", json!({}), &cookie).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let trigger = |action: &str| {
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|job| job["action"] == action)
            .map(|job| (job["automatic"].clone(), job["actor"].clone()))
            .unwrap()
    };
    assert_eq!(trigger("preflight"), (json!(true), Value::Null));
    assert_eq!(trigger("activate"), (json!(false), json!("alice")));
    assert_eq!(trigger("recover"), (Value::Null, Value::Null));
}
