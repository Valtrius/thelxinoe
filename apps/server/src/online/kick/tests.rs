use super::*;
use crate::test_support::{call, fixture};
use axum::{extract::Query, http::StatusCode};
use std::{collections::BTreeMap, sync::Arc};
#[test]
fn channel_input_cannot_supply_a_foreign_url_or_path() {
    assert_eq!(slug("https://kick.com/Example").unwrap(), "example");
    for v in [
        "https://localhost/private",
        "https://kick.com.attacker.test/a",
        "https://user@kick.com/a",
        "https://kick.com/a/b",
        "a?x=1",
        "../a",
    ] {
        assert!(slug(v).is_err());
    }
}
#[tokio::test]
async fn tracking_and_metadata_are_private_and_removed_generation_stays_removed() {
    let (_temp, mut state, alice) = fixture().await;
    state
        .secrets
        .put(
            &state.db,
            "provider.kick".into(),
            br#"{"client_id":"fixture","client_secret":"application-secret"}"#,
        )
        .await
        .unwrap();
    let stub=Router::new().route("/token",post(|axum::Form(form):axum::Form<BTreeMap<String,String>>|async move{assert_eq!(form["client_secret"],"application-secret");Json(json!({"access_token":"app-token-secret","expires_in":3600}))}))
        .route("/channels",get(|headers:HeaderMap,Query(query):Query<BTreeMap<String,String>>|async move{assert_eq!(headers["authorization"],"Bearer app-token-secret");assert_eq!(query["slug"],"fixture");Json(json!({"data":[{"slug":"fixture","stream_title":"Live title","category":{"name":"Science"},"stream":{"is_live":true,"viewer_count":123,"key":"never-expose-stream-key"}}]}))}));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, stub).await.unwrap() });
    let runtime = Arc::get_mut(&mut state.online).unwrap();
    runtime.http = reqwest::Client::new();
    runtime.kick.api = format!("http://{address}");
    runtime.kick.token_url = format!("http://{address}/token");
    assert_eq!(
        call(
            &state,
            "/api/v1/online/kick/channels",
            "POST",
            json!({"channel":"https://kick.com/fixture"}),
            &alice
        )
        .await
        .0,
        StatusCode::OK
    );
    tick(&state).await.unwrap();
    let feed = call(&state, "/api/v1/online/kick", "GET", Value::Null, &alice).await;
    assert_eq!(feed.2["items"][0]["live"], true);
    assert_eq!(feed.2["items"][0]["viewers"], 123);
    assert!(!feed.2.to_string().contains("secret"));
    assert!(!feed.2.to_string().contains("stream-key"));
    let bob =
        crate::test_support::issue_session(&state.db, "bob".into(), "web".into(), "Bob".into())
            .await
            .unwrap();
    let bob = format!("thelxinoe_session={bob}");
    assert_eq!(
        call(&state, "/api/v1/online/kick", "GET", Value::Null, &bob)
            .await
            .2["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert_eq!(
        call(
            &state,
            "/api/v1/admin/online/kick",
            "PUT",
            json!({"client_id":"fixture","client_secret":"replace"}),
            &bob
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let t=state.db.write("test.fixture", |db|Ok(db.query_row("SELECT c.generation,a.generation FROM kick_channels c JOIN online_accounts a ON a.user_id=c.user_id AND a.provider='kick'",[],|r|Ok(Turn{user:"alice".into(),slug:"fixture".into(),generation:r.get(0)?,account:r.get(1)?,failures:0}))?)).await.unwrap();
    assert_eq!(
        call(
            &state,
            "/api/v1/online/kick/channels/fixture",
            "DELETE",
            json!({}),
            &alice
        )
        .await
        .0,
        StatusCode::OK
    );
    step(&state, &t).await.unwrap();
    assert_eq!(
        call(&state, "/api/v1/online/kick", "GET", Value::Null, &alice)
            .await
            .2["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    call(
        &state,
        "/api/v1/online/kick/channels",
        "POST",
        json!({"channel":"fixture"}),
        &alice,
    )
    .await;
    step(&state, &t).await.unwrap();
    assert!(
        call(&state, "/api/v1/online/kick", "GET", Value::Null, &alice)
            .await
            .2["items"][0]["live"]
            .is_null()
    );
    call(&state, "/api/v1/online/kick", "DELETE", json!({}), &alice).await;
    tick(&state).await.unwrap();
    let feed = call(&state, "/api/v1/online/kick", "GET", Value::Null, &alice).await;
    assert_eq!(feed.2["connected"], false);
    assert_eq!(feed.2["items"].as_array().unwrap().len(), 1);
    call(
        &state,
        "/api/v1/online/kick/data",
        "DELETE",
        json!({}),
        &alice,
    )
    .await;
    assert_eq!(
        call(&state, "/api/v1/online/kick", "GET", Value::Null, &alice)
            .await
            .2["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    server.abort();
}

#[tokio::test]
async fn a_poll_reads_only_what_changed_and_every_failure() {
    let (_temp, state, alice) = fixture().await;
    let read_at = now();
    state
        .db
        .write("test.fixture", move |db| {
            for (slug, live, updated, error) in [
                ("steady", 1, read_at - 60, None),
                ("offline", 0, read_at - 60, None),
                ("failed", 0, read_at - 60, Some("Unavailable")),
                ("fresh", 1, read_at + 5, None),
                ("waiting", 0, 0, None),
            ] {
                db.execute(
                    "INSERT INTO kick_channels(user_id,slug,generation,live,updated_at,error) VALUES ('alice',?1,'g',?2,?3,?4)",
                    params![slug, live, updated, error],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let read = async |query: &str| {
        let path = format!("/api/v1/online/kick{query}");
        let feed = call(&state, &path, "GET", Value::Null, &alice).await.2;
        let mut slugs = feed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["slug"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        slugs.sort();
        (feed, slugs)
    };
    let (whole, slugs) = read("").await;
    assert_eq!(slugs, ["failed", "fresh", "offline", "steady", "waiting"]);
    assert!(whole["at"].as_i64().unwrap() >= read_at - 1);
    let (changes, slugs) = read(&format!("?since={read_at}")).await;
    assert_eq!(slugs, ["failed", "fresh", "waiting"]);
    assert_eq!(changes["total"], 5);
    assert_eq!(read("?live=true").await.1, ["failed", "fresh", "steady"]);
}
