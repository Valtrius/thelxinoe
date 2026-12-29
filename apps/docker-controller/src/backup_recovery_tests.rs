use super::*;
use crate::test_support::{Docker, Fault};

/// Plaintext directories still held for an operation.
fn plaintext(key: &str) -> Vec<String> {
    let mut found: Vec<String> = std::fs::read_dir(work(key))
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().is_dir())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

#[tokio::test]
async fn startup_recovers_early_restore_failure_and_accepts_the_same_archive() {
    for fault in [
        Fault::StartBefore("original"),
        Fault::StartReply("original"),
    ] {
        let fixture = Docker::new();
        fixture
            .scope(async {
                let d: Deployment = fixture.backup_deployment();
                store::write_json(&store::root().join("desired-state.json"), &d).unwrap();
                store::write_json(&store::root().join("generations/1/desired-state.json"), &d)
                    .unwrap();
                let (_, mut components, _) = inspect(&d).await.unwrap();
                components[0].running = true;
                let key = thelxinoe_core::id();
                let mut r = Record {
                    id: key.clone(),
                    stage: "restore-queued".into(),
                    created_at: 1,
                    error: None,
                    components: components.clone(),
                    recovery: Some(format!("recovery-{}", thelxinoe_core::id())),
                    recovery_ready: false,
                    rollback_phase: Some(RollbackPhase::Copying),
                    release_restore: None,
                    automatic: false,
                    contents: vec![],
                    excluded: vec![],
                    generation: None,
                    format: Format::Encrypted,
                    sha256: None,
                };
                let snapshot = work(&key).join("archive-source");
                std::fs::create_dir_all(snapshot.join("server")).unwrap();
                std::fs::write(snapshot.join("server/marker"), "valid-archive").unwrap();
                let mut manifest = serde_json::to_value(Manifest {
                    format: 1,
                    created_at: 1,
                    deployment: d.clone(),
                    services: vec![],
                    components,
                    excluded: vec![],
                })
                .unwrap();
                // Archives from 0.0.3 and earlier also hold Compose pins that nothing reads.
                manifest["compose"] = json!({"name":"thelxinoe","services":{}});
                store::write_json(&snapshot.join("manifest.json"), &manifest).unwrap();
                let archive = archive_root().join(format!("{key}.age"));
                let passphrase = "early restore regression passphrase";
                thelxinoe_backup::encrypt(&snapshot, &archive, passphrase.into()).unwrap();
                let archive_bytes = std::fs::read(&archive).unwrap();
                record(&r).unwrap();
                fixture.fault(fault);
                assert!(rollback_original(&d, &mut r, false).await.is_err());
                let interrupted: Record = store::read(&work(&key).join("operation.json")).unwrap();
                assert_eq!(interrupted.stage, Stage::RollbackActivating);
                assert!(!interrupted.recovery_ready);
                if fixture.running("original") {
                    std::fs::write(fixture.root().join("appdata/marker"), "new-production-data")
                        .unwrap();
                }
                recover_interrupted().await.unwrap();
                let recovered: Record = store::read(&work(&key).join("operation.json")).unwrap();
                assert_eq!(recovered.stage, Stage::RestoreFailed);
                assert_eq!(fixture.copies(), 0);
                if fault == Fault::StartReply("original") {
                    assert_eq!(
                        std::fs::read_to_string(fixture.root().join("appdata/marker")).unwrap(),
                        "new-production-data"
                    );
                }
                assert_eq!(std::fs::read(&archive).unwrap(), archive_bytes);
                let response = restore(
                    State(Runtime(Default::default())),
                    Path(key.clone()),
                    Json(RestoreInput {
                        passphrase: Some(passphrase.into()),
                        components: None,
                    }),
                )
                .await
                .unwrap();
                assert_eq!(response.0["stage"], "restore-queued");
                tokio::time::timeout(std::time::Duration::from_secs(15), async {
                    loop {
                        let retried: Record =
                            store::read(&work(&key).join("operation.json")).unwrap();
                        if retried.stage == Stage::Restored {
                            break;
                        }
                        assert!(
                            matches!(
                                retried.stage.as_str(),
                                "restore-queued" | "restoring" | "restore-activating"
                            ),
                            "{}: {:?}",
                            retried.stage,
                            retried.error
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                assert!(fixture.running("original"));
                assert_eq!(fixture.copies(), 2);
            })
            .await;
    }
}

#[tokio::test]
async fn partial_backup_restart_recovery_preserves_new_writes() {
    for fault in [
        Fault::JournalBefore("rollback-activating"),
        Fault::JournalAfter("rollback-activating"),
        Fault::StartBefore("original"),
        Fault::StartReply("second"),
    ] {
        let fixture = Docker::new();
        fixture.scope(async {
            let (mut d, _): (Deployment,Value) = fixture.update();
            d.appdata_source = fixture.root().to_string_lossy().into_owned();
            let second = fixture.add_component("second");
            let mut r: Record = serde_json::from_value(json!({"id":"22222222-2222-2222-2222-222222222222","stage":"restoring","created_at":1,"error":null,"components":[{"key":"server","container":"original","source":fixture.root().join("appdata"),"running":true},{"key":"service","container":"second","source":second,"running":true}],"recovery":"recovery-33333333-3333-3333-3333-333333333333","recovery_ready":true,"rollback_phase":"copying"})).unwrap();
            for key in ["server","service"] {
                let source = work(&r.id).join(r.recovery.as_ref().unwrap()).join(key);
                std::fs::create_dir_all(&source).unwrap();
                std::fs::write(source.join("marker"),"recovery-snapshot").unwrap();
            }
            record(&r).unwrap();
            fixture.fault(fault);
            assert!(rollback_original(&d,&mut r,true).await.is_err());
            let copies = fixture.copies();
            if fixture.running("second") {
                std::fs::write(fixture.root().join("second/marker"),"new-production-data").unwrap();
            }
            let mut recovered: Record = store::read(&work(&r.id).join("operation.json")).unwrap();
            rollback_original(&d,&mut recovered,true).await.unwrap();
            let expected_copies = if fault == Fault::JournalBefore("rollback-activating") { copies+2 } else { copies };
            assert_eq!(fixture.copies(),expected_copies);
            for source in ["appdata","second"] { std::fs::write(fixture.root().join(source).join("marker"),"new-production-data").unwrap(); }
            let mut recovered: Record = store::read(&work(&r.id).join("operation.json")).unwrap();
            rollback_original(&d,&mut recovered,true).await.unwrap();
            assert_eq!(fixture.copies(),expected_copies);
            for source in ["appdata","second"] { assert_eq!(std::fs::read_to_string(fixture.root().join(source).join("marker")).unwrap(),"new-production-data"); }
            assert!(fixture.running("original") && fixture.running("second"));
        }).await;
    }
}

// A component that resumed during an interrupted restore keeps what it wrote, and no
// operation's recovery keeps the controller from starting.
#[tokio::test]
async fn startup_never_overwrites_a_resumed_component_or_stops_on_recovery() {
    let fixture = Docker::new();
    fixture
        .scope(async {
            let d: Deployment = fixture.backup_deployment();
            store::write_json(&store::root().join("desired-state.json"), &d).unwrap();
            store::write_json(&store::root().join("generations/1/desired-state.json"), &d).unwrap();
            let (_, mut components, _) = inspect(&d).await.unwrap();
            components[0].running = true;
            let key = thelxinoe_core::id();
            let r = Record {
                id: key.clone(),
                stage: "restoring".into(),
                created_at: 1,
                error: None,
                components,
                recovery: Some(format!("recovery-{}", thelxinoe_core::id())),
                recovery_ready: true,
                rollback_phase: Some(RollbackPhase::Copying),
                release_restore: None,
                automatic: false,
                contents: vec![],
                excluded: vec![],
                generation: None,
                format: Format::Encrypted,
                sha256: None,
            };
            private_dir(&work(&key)).unwrap();
            record(&r).unwrap();
            let broken = thelxinoe_core::id();
            private_dir(&work(&broken)).unwrap();
            std::fs::write(work(&broken).join("operation.json"), "{unreadable").unwrap();
            // Its restart policy brought the component back before the controller did.
            updates::start("original").await.unwrap();
            std::fs::write(
                fixture.root().join("appdata/marker"),
                "written-after-resume",
            )
            .unwrap();
            recover_interrupted().await.unwrap();
            let refused: Record = store::read(&work(&key).join("operation.json")).unwrap();
            assert!(
                refused.rollback_phase == Some(RollbackPhase::Activating),
                "{}: {:?}",
                refused.stage,
                refused.error
            );
            assert!(refused.error.as_deref().unwrap().contains("resumed"));
            recover_interrupted().await.unwrap();
            let settled: Record = store::read(&work(&key).join("operation.json")).unwrap();
            assert_eq!(settled.stage, Stage::RestoreFailed);
            assert_eq!(fixture.copies(), 0);
            assert_eq!(
                std::fs::read_to_string(fixture.root().join("appdata/marker")).unwrap(),
                "written-after-resume"
            );
            assert!(fixture.running("original"));
        })
        .await;
}

#[tokio::test]
async fn automatic_rotation_spares_manual_imported_and_unfinished_backups() {
    let fixture = Docker::new();
    fixture
        .scope(async {
            // Retention counts automatic archives of both formats together.
            let operation = |n: u8, stage: &str, automatic: bool| {
                let format = if n.is_multiple_of(2) { "plaintext" } else { "encrypted" };
                let r: Record = serde_json::from_value(json!({"id":format!("00000000-0000-0000-0000-{n:012}"),"stage":stage,"created_at":n,"error":null,"components":[],"automatic":automatic,"format":format})).unwrap();
                private_dir(&work(&r.id)).unwrap();
                record(&r).unwrap();
                if Stage::from(stage).archived() {
                    std::fs::write(archive_path(&r.id, r.format), "archive").unwrap();
                }
                r
            };
            let manual = operation(1, "complete", false);
            let oldest = operation(2, "complete", true);
            let older = operation(3, "complete", true);
            let restored = operation(4, "restored", true);
            let failed = operation(5, "failed", true);
            let unfinished = operation(6, "recovery-required", true);
            let imported = "00000000-0000-0000-0000-000000000099";
            std::fs::write(archive_root().join(format!("{imported}.age")), "archive").unwrap();
            let exists = |id: &str| work(id).join("operation.json").is_file() || Format::ALL.iter().any(|f| archive_path(id, *f).is_file());
            // A failed attempt only supersedes older failures; every archive survives it.
            let attempt = operation(7, "failed", true);
            prune(&attempt, 1).unwrap();
            assert!(!exists(&failed.id));
            assert!([&oldest, &older, &restored, &attempt].iter().all(|r| exists(&r.id)));
            let current = operation(8, "complete", true);
            prune(&current, 2).unwrap();
            for removed in [&oldest, &older, &attempt] {
                assert!(!exists(&removed.id), "{}", removed.id);
            }
            for kept in [&manual, &restored, &unfinished, &current] {
                assert!(exists(&kept.id), "{}", kept.id);
            }
            assert!(exists(imported));
            assert_eq!(list().await.unwrap().0["items"].as_array().unwrap().len(), 5);
            // Keeping one leaves only the newest automatic archive.
            let newest = operation(9, "complete", true);
            prune(&newest, 1).unwrap();
            for removed in [&restored, &current] {
                assert!(!exists(&removed.id), "{}", removed.id);
            }
            for kept in [&manual, &unfinished, &newest] {
                assert!(exists(&kept.id), "{}", kept.id);
            }
            assert!(exists(imported));
        })
        .await;
}

#[tokio::test]
async fn deleting_removes_finished_and_imported_archives_but_never_unfinished_ones() {
    let fixture = Docker::new();
    fixture
        .scope(async {
            let operation = |n: u8, stage: &str| {
                let r: Record = serde_json::from_value(json!({"id":format!("00000000-0000-0000-0000-{n:012}"),"stage":stage,"created_at":n,"error":null,"components":[],"format":"plaintext"})).unwrap();
                private_dir(&work(&r.id)).unwrap();
                record(&r).unwrap();
                std::fs::write(archive_path(&r.id, r.format), "archive").unwrap();
                r.id
            };
            let exists = |id: &str| work(id).exists() || Format::ALL.iter().any(|f| archive_path(id, *f).is_file());
            let runtime = Runtime(Default::default());
            let delete = |key: &str| remove(State(runtime.clone()), Path(key.to_owned()));
            let manual = operation(1, "complete");
            let failed = operation(2, "failed");
            let unfinished = operation(3, "restoring");
            let imported = "00000000-0000-0000-0000-000000000099";
            std::fs::write(archive_root().join(format!("{imported}.age")), "archive").unwrap();
            let held = runtime.0.try_lock_owned().unwrap();
            assert_eq!(delete(&manual).await.unwrap_err().0, StatusCode::LOCKED);
            drop(held);
            for key in [manual.as_str(), &failed, imported] {
                assert_eq!(delete(key).await.unwrap().0["deleted"], true);
                assert!(!exists(key), "{key}");
            }
            assert_eq!(delete(&unfinished).await.unwrap_err().0, StatusCode::CONFLICT);
            assert!(exists(&unfinished));
            assert_eq!(delete(imported).await.unwrap_err().0, StatusCode::NOT_FOUND);
            assert_eq!(delete("../stack").await.unwrap_err().0, StatusCode::BAD_REQUEST);
            assert_eq!(list().await.unwrap().0["items"].as_array().unwrap().len(), 1);
        })
        .await;
}

#[tokio::test]
async fn retried_automatic_backup_returns_the_original_operation() {
    let fixture = Docker::new();
    fixture
        .scope(async {
            let key = thelxinoe_core::id();
            let r: Record = serde_json::from_value(json!({"id":key,"stage":"snapshotting","created_at":1,"error":null,"components":[],"automatic":true})).unwrap();
            private_dir(&work(&key)).unwrap();
            record(&r).unwrap();
            let runtime = Runtime(Default::default());
            // The original backup still owns the operation lock.
            let _held = runtime.0.try_lock_owned().unwrap();
            let request = |retain: usize| {
                Json(serde_json::from_value::<Creation>(json!({"passphrase":"retried automatic passphrase","automatic":{"id":key,"retain":retain}})).unwrap())
            };
            let response = create(State(runtime.clone()), request(7)).await.unwrap();
            assert_eq!(response.0["id"], key);
            assert_eq!(response.0["stage"], "snapshotting");
            assert_eq!(response.0["automatic"], true);
            assert!(create(State(runtime.clone()), request(0)).await.is_err());
            let manual = Json(serde_json::from_value::<Creation>(json!({"passphrase":"retried automatic passphrase"})).unwrap());
            assert!(create(State(runtime), manual).await.is_err());
        })
        .await;
}

#[tokio::test]
async fn backups_leave_held_services_running_and_restore_every_owned_service_by_default() {
    const INSTALLED: &str = "44444444-4444-4444-4444-444444444444";
    const TRANSFERRED: &str = "55555555-5555-5555-5555-555555555555";
    const HELD: &str = "66666666-6666-6666-6666-666666666666";
    let fixture = Docker::new();
    fixture
        .scope(async {
            let d: Deployment = fixture.backup_deployment();
            store::write_json(&store::root().join("desired-state.json"), &d).unwrap();
            store::write_json(&store::root().join("generations/1/desired-state.json"), &d)
                .unwrap();
            updates::start("original").await.unwrap();
            for (key, container, kind, origin, hold) in [
                (INSTALLED, "installed", "prowlarr", "installed", Value::Null),
                (TRANSFERRED, "transferred", "radarr", "transferred", Value::Null),
                // A transfer still holds this service, so it stays out of the archive.
                (HELD, "held", "sonarr", "transferred", json!("transfer")),
            ] {
                let source = fixture.root().join(container);
                std::fs::create_dir_all(&source).unwrap();
                std::fs::write(source.join("marker"), format!("{container}-before")).unwrap();
                let raw = json!({"Id":container,"Name":format!("/{container}"),"Image":"sha256:image",
                    "Config":{"Image":"image","Labels":{"app.thelxinoe.deployment":"deployment","app.thelxinoe.managed-id":key}},
                    "HostConfig":{},"Mounts":[{"Type":"bind","Source":source,"Destination":"/config","RW":true}],
                    "State":{"Running":true,"StartedAt":"2026-10-01T00:00:00Z"},
                    "NetworkSettings":{"Networks":{"media":{}}}});
                fixture.insert(container, raw.clone());
                let service: Managed = serde_json::from_value(json!({"id":key,"kind":kind,
                    "container":container,"name":container,"image":"image","phase":"active",
                    "spec":{},"expected":policy::fingerprint(&raw),"origin":origin,"hold":hold})).unwrap();
                save(&service).unwrap();
            }
            std::fs::write(fixture.root().join("appdata/marker"), "server-before").unwrap();
            let held_started = fixture.started_at("held");
            let passphrase = "partial backup regression passphrase";
            let created = create(
                State(Runtime(Default::default())),
                Json(Creation {
                    passphrase: Some(passphrase.into()),
                    format: Format::Encrypted,
                    automatic: None,
                }),
            )
            .await
            .unwrap()
            .0;
            assert_eq!(created["excluded"][0]["key"], HELD);
            assert!(
                created["excluded"][0]["reason"]
                    .as_str()
                    .unwrap()
                    .contains("ownership transfer or recovery")
            );
            let contents = |value: &Value| {
                value["components"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|c| c["key"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            };
            assert_eq!(contents(&created), ["server", INSTALLED, TRANSFERRED]);
            let key = created["id"].as_str().unwrap().to_owned();
            let finished = |stage: &'static str| {
                let key = key.clone();
                async move {
                    tokio::time::timeout(std::time::Duration::from_secs(15), async {
                        loop {
                            let r: Record =
                                store::read(&work(&key).join("operation.json")).unwrap();
                            if r.stage.as_str() == stage {
                                return r;
                            }
                            assert!(r.error.is_none(), "{}: {:?}", r.stage, r.error);
                            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                        }
                    })
                    .await
                    .unwrap()
                }
            };
            finished("complete").await;
            assert_eq!(fixture.copies(), 3);
            assert!(fixture.running("held"));
            let restore_with = |components: Option<Vec<String>>| {
                restore(
                    State(Runtime(Default::default())),
                    Path(key.clone()),
                    Json(RestoreInput {
                        passphrase: Some(passphrase.into()),
                        components,
                    }),
                )
            };
            // Without a choice, every recorded Owned service is restored with the server.
            let transferred_started = fixture.started_at("transferred");
            assert_eq!(
                restore_with(None).await.unwrap().0["stage"],
                "restore-queued"
            );
            finished("restored").await;
            assert_eq!(fixture.copies(), 3 + 6);
            assert_ne!(fixture.started_at("transferred"), transferred_started);
            assert_eq!(plaintext(&key), Vec::<String>::new());
            for (rejected, status) in [
                (vec![], StatusCode::BAD_REQUEST),
                (vec![TRANSFERRED.to_owned(), TRANSFERRED.to_owned()], StatusCode::BAD_REQUEST),
                (vec![HELD.to_owned()], StatusCode::CONFLICT),
            ] {
                assert_eq!(restore_with(Some(rejected)).await.unwrap_err().0, status);
            }
            assert_eq!(plaintext(&key), Vec::<String>::new());
            // An explicit choice restores only that service; the server keeps running.
            let server_started = fixture.started_at("original");
            assert_eq!(
                restore_with(Some(vec![TRANSFERRED.to_owned()])).await.unwrap().0["stage"],
                "restore-queued"
            );
            let r = finished("restored").await;
            assert_eq!(fixture.copies(), 3 + 6 + 2);
            assert_eq!(fixture.started_at("original"), server_started);
            assert_eq!(contents(&public(&r)).len(), 3);
            assert!(fixture.running("held"));
            assert_eq!(fixture.started_at("held"), held_started);
            assert_eq!(plaintext(&key), Vec::<String>::new());
            // A service update since the backup replaced the container and image; its
            // configuration restores into the updated service, whose record stays current.
            let source = fixture.root().join("transferred");
            let updated = json!({"Id":"transferred-v2","Name":"/transferred","Image":"sha256:image2",
                "Config":{"Image":"image2","Labels":{"app.thelxinoe.deployment":"deployment","app.thelxinoe.managed-id":TRANSFERRED}},
                "HostConfig":{},"Mounts":[{"Type":"bind","Source":source,"Destination":"/config","RW":true}],
                "State":{"Running":true,"StartedAt":"2026-10-02T00:00:00Z"},
                "NetworkSettings":{"Networks":{"media":{}}}});
            fixture.insert("transferred-v2", updated.clone());
            assert!(
                request(reqwest::Method::DELETE, "/containers/transferred?force=true", None)
                    .await
                    .is_ok()
            );
            let mut service = load(TRANSFERRED).unwrap();
            (service.container, service.image) = ("transferred-v2".into(), "image2".into());
            service.expected = policy::fingerprint(&updated);
            save(&service).unwrap();
            std::fs::write(source.join("marker"), "written-after-update").unwrap();
            assert_eq!(
                restore_with(Some(vec![TRANSFERRED.to_owned()])).await.unwrap().0["stage"],
                "restore-queued"
            );
            finished("restored").await;
            // Captured, restored, then written by the restarted service in this fixture.
            assert_eq!(fixture.copies(), 3 + 6 + 2 + 2);
            assert_ne!(
                std::fs::read_to_string(source.join("marker")).unwrap(),
                "written-after-update"
            );
            let current = load(TRANSFERRED).unwrap();
            assert_eq!(
                (current.container.as_str(), current.image.as_str()),
                ("transferred-v2", "image2")
            );
            assert!(fixture.running("transferred-v2"));
        })
        .await;
}

#[tokio::test]
async fn final_operations_keep_no_plaintext_but_recovery_keeps_its_capture() {
    let fixture = Docker::new();
    fixture
        .scope(async {
            let operation = |n: u8, stage: &str, leftovers: &[&str]| {
                let key = format!("00000000-0000-0000-0000-{n:012}");
                let r: Record = serde_json::from_value(json!({"id":key,"stage":stage,
                    "created_at":n,"error":null,"components":[]}))
                .unwrap();
                private_dir(&work(&key)).unwrap();
                record(&r).unwrap();
                for leftover in leftovers {
                    std::fs::create_dir_all(work(&key).join(leftover)).unwrap();
                    std::fs::write(work(&key).join(leftover).join("master.key"), "secret").unwrap();
                }
                r
            };
            // Leftovers from a crash or an older build are swept at startup.
            let failed = operation(1, "failed", &["snapshot"]);
            let restored = operation(
                2,
                "restored",
                &["11111111-1111-1111-1111-111111111111", "recovery-x"],
            );
            recover_interrupted().await.unwrap();
            for r in [&failed, &restored] {
                assert_eq!(plaintext(&r.id), Vec::<String>::new(), "{}", r.stage);
                assert!(work(&r.id).join("operation.json").is_file());
            }
            // Manual recovery still needs the captured state.
            let required = operation(3, "recovery-required", &["recovery-x"]);
            discard_plaintext(&required).unwrap();
            assert_eq!(plaintext(&required.id), ["recovery-x"]);
        })
        .await;
}

// Switching formats leaves every earlier archive restorable with what it needs.
#[tokio::test]
async fn encrypted_and_plaintext_archives_restore_side_by_side() {
    let fixture = Docker::new();
    fixture
        .scope(async {
            let d: Deployment = fixture.backup_deployment();
            store::write_json(&store::root().join("desired-state.json"), &d).unwrap();
            store::write_json(&store::root().join("generations/1/desired-state.json"), &d).unwrap();
            updates::start("original").await.unwrap();
            let marker = fixture.root().join("appdata/marker");
            let passphrase = "side by side regression passphrase";
            let creation = |passphrase: Option<&str>, format: Format| {
                create(
                    State(Runtime(Default::default())),
                    Json(Creation {
                        passphrase: passphrase.map(Into::into),
                        format,
                        automatic: None,
                    }),
                )
            };
            let restoring = |key: &str, passphrase: Option<&str>| {
                restore(
                    State(Runtime(Default::default())),
                    Path(key.to_owned()),
                    Json(RestoreInput {
                        passphrase: passphrase.map(Into::into),
                        components: None,
                    }),
                )
            };
            let settle = |key: String, stage: &'static str| async move {
                tokio::time::timeout(std::time::Duration::from_secs(15), async {
                    loop {
                        let r: Record = store::read(&work(&key).join("operation.json")).unwrap();
                        if r.stage.as_str() == stage {
                            return r;
                        }
                        assert!(r.error.is_none(), "{}: {:?}", r.stage, r.error);
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap()
            };
            for (passphrase, format) in [
                (None, Format::Encrypted),
                (Some(passphrase), Format::Plaintext),
            ] {
                assert_eq!(
                    creation(passphrase, format).await.unwrap_err().0,
                    StatusCode::BAD_REQUEST
                );
            }
            let mut keys = vec![];
            for (n, (passphrase, format)) in [
                (Some(passphrase), Format::Encrypted),
                (None, Format::Plaintext),
            ]
            .into_iter()
            .enumerate()
            {
                std::fs::write(&marker, format!("state-{n}")).unwrap();
                let created = creation(passphrase, format).await.unwrap().0;
                let key = created["id"].as_str().unwrap().to_owned();
                let r = settle(key.clone(), "complete").await;
                assert!(r.format == format);
                assert_eq!(r.sha256.is_some(), format == Format::Plaintext);
                keys.push(key);
            }
            let (encrypted, unencrypted) = (keys[0].clone(), keys[1].clone());
            let archive = archive_path(&unencrypted, Format::Plaintext);
            assert_eq!(
                std::fs::metadata(&archive).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let mut bytes = std::fs::read(&archive).unwrap();
            let at = bytes.windows(7).position(|w| w == b"state-1").unwrap();
            assert!(
                !std::fs::read(archive_path(&encrypted, Format::Encrypted))
                    .unwrap()
                    .windows(7)
                    .any(|w| w == b"state-0")
            );
            let listed = list().await.unwrap().0;
            let entry = |key: &str| {
                listed["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|item| item["id"] == key)
                    .unwrap()
                    .clone()
            };
            assert_eq!(entry(&encrypted)["archive"], format!("{encrypted}.age"));
            assert_eq!(entry(&encrypted)["format"], "encrypted");
            assert_eq!(entry(&unencrypted)["archive"], format!("{unencrypted}.tar"));
            assert_eq!(entry(&unencrypted)["format"], "plaintext");
            assert_eq!(
                restoring(&encrypted, None).await.unwrap_err().0,
                StatusCode::BAD_REQUEST
            );
            for (key, passphrase) in [(&encrypted, Some(passphrase)), (&unencrypted, None)] {
                let copies = fixture.copies();
                assert_eq!(
                    restoring(key, passphrase).await.unwrap().0["stage"],
                    "restore-queued"
                );
                settle(key.clone(), "restored").await;
                assert_eq!(fixture.copies(), copies + 2);
                assert_eq!(plaintext(key), Vec::<String>::new());
            }
            // An archive changed since its backup is refused before anything stops.
            bytes[at] = b'S';
            std::fs::write(&archive, &bytes).unwrap();
            let started = fixture.started_at("original");
            assert_eq!(
                restoring(&unencrypted, None).await.unwrap_err().0,
                StatusCode::CONFLICT
            );
            assert_eq!(fixture.started_at("original"), started);
            assert_eq!(plaintext(&unencrypted), Vec::<String>::new());
            // A plaintext archive copied in without its record restores as imported.
            bytes[at] = b's';
            let imported = thelxinoe_core::id();
            std::fs::write(archive_path(&imported, Format::Plaintext), &bytes).unwrap();
            let listed = list().await.unwrap().0;
            let item = listed["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["id"] == imported.as_str())
                .unwrap()
                .clone();
            assert_eq!(
                (item["stage"].as_str(), item["format"].as_str()),
                (Some("imported"), Some("plaintext"))
            );
            assert_eq!(
                restoring(&imported, None).await.unwrap().0["stage"],
                "restore-queued"
            );
            let r = settle(imported.clone(), "restored").await;
            assert!(r.format == Format::Plaintext && r.sha256.is_none());
        })
        .await;
}
