use super::*;
use crate::test_support::Docker;

fn sha(c: char) -> String {
    format!("sha256:{}", c.to_string().repeat(64))
}

#[test]
fn only_unused_images_named_by_thelxinoe_alone_are_collectable() {
    let image = |id: char, tags: &[&str], digests: &[&str]| json!({"Id":sha(id),"RepoTags":tags,"RepoDigests":digests,"Size":1000,"Containers":-1});
    let server = |c: char| format!("ghcr.io/valtrius/thelxinoe-server@{}", sha(c));
    let radarr = |c: char| format!("lscr.io/linuxserver/radarr@{}", sha(c));
    let mut used = image('j', &[], &[&radarr('j')]);
    used["Containers"] = json!(1);
    let images = json!([
        image('a', &["thelxinoe-recovery-server:aaaa"], &[&server('a')]),
        image('b', &["<none>:<none>"], &[&radarr('b')]),
        image('c', &["lscr.io/linuxserver/radarr:latest"], &[&radarr('c')]),
        image(
            'd',
            &["thelxinoe-recovery-server:dddd", "mine:old"],
            &[&server('d')]
        ),
        image('e', &[], &[&format!("nginx@{}", sha('e'))]),
        image('f', &[], &["<none>@<none>"]),
        image('g', &["thelxinoe-recovery-server:gggg"], &[&server('g')]),
        image('h', &[], &[&radarr('h')]),
        image(
            'i',
            &["docker.io/library/thelxinoe-controller-worker:iiii"],
            &[]
        ),
        // The containerd image store's shape: digest references among the tags too.
        image(
            'k',
            &[&radarr('k'), "thelxinoe-recovery-server:kkkk"],
            &[
                &radarr('k'),
                &format!("thelxinoe-recovery-server@{}", sha('k'))
            ]
        ),
        image(
            'l',
            &["lscr.io/linuxserver/radarr:latest", &radarr('l')],
            &[&radarr('l')]
        ),
        used,
    ]);
    let keep = HashSet::from([sha('g'), radarr('h')]);
    let mut owned: HashSet<String> = TAG_REPOSITORIES.iter().map(|r| (*r).to_owned()).collect();
    owned.extend([
        "lscr.io/linuxserver/radarr".to_owned(),
        "ghcr.io/valtrius/thelxinoe-server".to_owned(),
    ]);
    let removals = collectable(&images, &keep, &owned);
    assert_eq!(
        removals,
        vec![
            Removal {
                id: sha('a'),
                references: vec!["thelxinoe-recovery-server:aaaa".into(), server('a')],
                size: 1000
            },
            Removal {
                id: sha('b'),
                references: vec![radarr('b')],
                size: 1000
            },
            Removal {
                id: sha('i'),
                references: vec!["docker.io/library/thelxinoe-controller-worker:iiii".into()],
                size: 1000
            },
            Removal {
                id: sha('k'),
                references: vec![
                    "thelxinoe-recovery-server:kkkk".into(),
                    radarr('k'),
                    format!("thelxinoe-recovery-server@{}", sha('k')),
                ],
                size: 1000
            },
        ]
    );
}

#[test]
fn repositories_drop_tags_digests_and_docker_hub_prefixes() {
    for (reference, expected) in [
        ("thelxinoe-recovery-server:abc", "thelxinoe-recovery-server"),
        (
            "docker.io/library/thelxinoe-controller-worker:abc",
            "thelxinoe-controller-worker",
        ),
        ("docker.io/someone/app:1", "someone/app"),
        (
            "lscr.io/linuxserver/radarr@sha256:abc",
            "lscr.io/linuxserver/radarr",
        ),
        (
            "ghcr.io/valtrius/thelxinoe-server:latest",
            "ghcr.io/valtrius/thelxinoe-server",
        ),
        ("localhost:5000/app", "localhost:5000/app"),
        ("localhost:5000/app:1@sha256:abc", "localhost:5000/app"),
    ] {
        assert_eq!(repository(reference), expected, "{reference}");
    }
}

#[tokio::test]
async fn collection_keeps_what_containers_services_updates_releases_and_backups_need() {
    let docker = Docker::new();
    let radarr = |c: char| format!("lscr.io/linuxserver/radarr@{}", sha(c));
    let release =
        |component: &str, c: char| format!("ghcr.io/valtrius/thelxinoe-{component}@{}", sha(c));
    let unnamed = |id: String, digest: String| json!({"Id":id,"RepoTags":[],"RepoDigests":[digest],"Size":1_000_000});
    let recovery = |c: char| {
        json!({"Id":sha(c),"RepoTags":[format!("thelxinoe-recovery-server:{}", c.to_string().repeat(64))],
            "RepoDigests":[release("server", c)],"Size":1_000_000})
    };
    // The test engine's existing container runs `old-image`.
    docker.add_image(unnamed("old-image".into(), radarr('0')));
    docker.add_image(json!({"Id":sha('a'),"RepoTags":["ghcr.io/valtrius/thelxinoe-server:latest"],"RepoDigests":[release("server",'a')]}));
    docker.add_image(unnamed(sha('b'), release("controller", 'b')));
    docker.add_image(recovery('c'));
    docker.add_image(recovery('d'));
    docker.add_image(unnamed(sha('e'), release("controller", 'e')));
    docker.add_image(unnamed(sha('f'), radarr('f')));
    docker.add_image(unnamed(sha('g'), radarr('g')));
    docker.add_image(unnamed(sha('h'), radarr('h')));
    docker.add_image(unnamed(sha('s'), radarr('s')));
    docker.add_image(json!({"Id":sha('n'),"RepoTags":["nginx:latest"],"RepoDigests":[format!("nginx@{}", sha('n'))]}));
    let removed = docker
        .scope(async {
            let deployment = |server: char, controller: char| {
                json!({"id":"deployment","generation":1,"version":"test",
                    "server":{"Id":"server","Image":sha(server),"Config":{"Image":"ghcr.io/valtrius/thelxinoe-server:latest"}},
                    "controller":{"Id":"controller","Image":sha(controller),"Config":{"Image":"ghcr.io/valtrius/thelxinoe-controller:latest"}},
                    "network":"media","media_source":"/media","appdata_source":"/state"})
            };
            // The backup captured generation 1, then an update installed generation 2.
            store::commit_generation(&store::root(), 1, &deployment('c', 'e')).unwrap();
            let mut current = deployment('a', 'b');
            current["generation"] = json!(2);
            store::commit_generation(&store::root(), 2, &current).unwrap();
            let backup = "33333333-3333-3333-3333-333333333333";
            store::write_json(
                &store::root().join(format!("backups/{backup}/operation.json")),
                &json!({"id":backup,"stage":"complete","created_at":1,"error":null,"components":[],"generation":1}),
            )
            .unwrap();
            store::write(&store::root().join(format!("backups/{backup}.age")), b"archive").unwrap();
            let service = "11111111-1111-1111-1111-111111111111";
            save(
                &serde_json::from_value(json!({"id":service,"kind":"radarr","container":"original",
                    "name":"service","image":radarr('s'),"phase":"active","spec":{},"expected":{}}))
                .unwrap(),
            )
            .unwrap();
            let update = |key: char, stage: &str, old: String, candidate: String| {
                let key = key.to_string().repeat(8) + "-2222-2222-2222-222222222222";
                store::write_json(
                    &store::root().join(format!("updates/{key}/update.json")),
                    &json!({"id":key,"service":service,"candidate":candidate,"stage":stage,
                        "classification":"compatible","error":null,
                        "old":{"id":service,"kind":"radarr","container":"original","name":"service",
                            "image":old,"phase":"active","spec":{},"expected":{}},
                        "was_running":true,"snapshot_complete":true,"recovery_complete":false,
                        "activation_crossed":false,"candidate_container":null,"replacement":null}),
                )
                .unwrap();
            };
            update('1', "ready", radarr('s'), radarr('f'));
            // A preflight for an image the service no longer runs can't activate.
            update('2', "ready", radarr('0'), radarr('g'));
            update('3', "committed", radarr('0'), radarr('h'));
            collect().await.unwrap()
        })
        .await;
    let mut kept = docker.image_ids();
    kept.sort();
    assert_eq!(
        kept,
        [
            "old-image".to_owned(),
            sha('a'),
            sha('b'),
            sha('c'),
            sha('e'),
            sha('f'),
            sha('n'),
            sha('s'),
        ]
    );
    assert_eq!(removed, (3, 3_000_000));
}
