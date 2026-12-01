#[path = "../../../tests/helpers/auth-session.rs"]
mod auth_session;
#[path = "../../../tests/helpers/server-config.rs"]
mod configuration;
#[path = "../../../tests/helpers/tool-runtime.rs"]
mod tool_runtime;
use axum::{
    body::{Body, Bytes},
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode},
};
use http_body_util::BodyExt;
use serde_json::{Value, json};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    path::Path,
    process::{Command, Stdio},
};
use thelxinoe_core::now;
use thelxinoe_server::{AppState, config::Config, router};
use tower::ServiceExt;

fn media(path: &Path) {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "lavfi",
        "-i",
        "color=s=160x90:r=24",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000",
        "-t",
        "18",
        "-c:v",
        "libx264",
        "-c:a",
        "aac",
        "-movflags",
        "+faststart",
    ])
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    let result = cmd.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

struct Server {
    _temp: tempfile::TempDir,
    state: AppState,
    token: String,
    media: String,
    file: String,
    generation: String,
    edition: String,
}

async fn server() -> Server {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("media");
    std::fs::create_dir(&root).unwrap();
    media(&root.join("Copy (2020).mp4"));
    std::fs::write(
        root.join("Copy (2020).en.srt"),
        "1\n00:00:01,000 --> 00:00:02,000\nHello\n",
    )
    .unwrap();
    let state = AppState::open(configuration::config(temp.path()))
        .await
        .unwrap();
    tool_runtime::install(&state.tools.runtime, &state.config.state.join("tools"));
    state.db.write("test.fixture", move|db|{
        db.execute("INSERT INTO library_roots(id,name,kind,path) VALUES ('root','Movies','movies',?1)",[root.to_string_lossy().to_string()])?;
        db.execute("INSERT INTO users(id,username,password_hash,role,created_at) VALUES ('user','viewer','unused','user',?1)",[now()])?;Ok(())
    }).await.unwrap();
    let root = thelxinoe_catalog::roots(&state.db).await.unwrap().remove(0);
    thelxinoe_catalog::scan(&state.db, root, state.tools.runtime.media().unwrap())
        .await
        .unwrap();
    let token =
        auth_session::issue_session(&state.db, "user".into(), "device".into(), "Phone".into())
            .await
            .unwrap();
    let (media, file, generation, edition) = state
        .db
        .write("test.fixture", |db| {
            Ok(db.query_row(
                "SELECT s.media_id,f.id,f.generation,f.edition FROM media_sources s JOIN media_files f ON f.id=s.file_id",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?)
        })
        .await
        .unwrap();
    Server {
        _temp: temp,
        state,
        token,
        media,
        file,
        generation,
        edition,
    }
}

impl Server {
    async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
        range: Option<&str>,
    ) -> (StatusCode, HeaderMap, Bytes) {
        let mut request = Request::builder()
            .uri(path)
            .method(method)
            .header("host", "media.test")
            .header("content-type", "application/json")
            .header("x-thelxinoe-client", "1")
            .header("authorization", format!("Bearer {}", self.token));
        if let Some(range) = range {
            request = request.header("range", range);
        }
        let mut request = request
            .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
            .unwrap();
        request.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:8000".parse::<std::net::SocketAddr>().unwrap(),
        ));
        let response = router(self.state.clone()).oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        (
            status,
            headers,
            response.into_body().collect().await.unwrap().to_bytes(),
        )
    }
    async fn json(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, bytes) = self.call(method, path, Some(body), None).await;
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }
    fn query(&self, generation: &str) -> String {
        format!(
            "media={}&file={}&generation={generation}",
            self.media, self.file
        )
    }
    fn copy(&self) -> Value {
        json!({"media_id":self.media,"file_id":self.file,"generation":self.generation,"edition":self.edition,"duration":18.0})
    }
    async fn read<T: rusqlite::types::FromSql + Send + 'static>(&self, sql: &'static str) -> T {
        self.state
            .db
            .write("test.read", move |db| {
                Ok(db.query_row(sql, [], |r| r.get(0))?)
            })
            .await
            .unwrap()
    }
}

fn options(containers: Value) -> Value {
    json!({"quality":"auto","capabilities":{"containers":containers,"video":["h264"],"audio":["aac"],"hls":true}})
}

#[tokio::test]
async fn a_device_copies_a_file_it_plays_as_it_is_with_its_subtitles() {
    let server = server().await;
    let (status, copy) = server
        .json(
            "POST",
            "/api/v1/device-copies",
            json!({"media_id":server.media,"options":options(json!(["mp4"]))}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{copy}");
    assert_eq!(copy["state"], "ready");
    assert_eq!(copy["file_id"], server.file.as_str());
    assert_eq!(copy["generation"], server.generation.as_str());
    let size = copy["size"].as_u64().unwrap();
    assert!(size > 1000);
    let subtitle = copy["subtitles"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(copy["subtitles"][0]["language"], "en");
    assert_eq!(copy["forced_subtitle"], Value::Null);

    let file = format!(
        "/api/v1/device-copies/file?{}",
        server.query(&server.generation)
    );
    let (status, headers, bytes) = server.call("GET", &file, None, Some("bytes=0-999")).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(bytes.len(), 1000);
    assert_eq!(headers["content-type"], "video/mp4");
    assert_eq!(
        headers["content-range"],
        format!("bytes 0-999/{size}").as_str()
    );

    // A copy that started from another file starts over.
    let replaced = format!("/api/v1/device-copies/file?{}", server.query("old"));
    let (status, _, bytes) = server.call("GET", &replaced, None, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(error["error"]["code"], "media_replaced");

    let (status, headers, bytes) = server
        .call(
            "GET",
            &format!(
                "/api/v1/device-copies/subtitles/{subtitle}?{}",
                server.query(&server.generation)
            ),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/vtt; charset=utf-8");
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(
        text.starts_with("WEBVTT") && text.contains("Hello"),
        "{text}"
    );

    // So does one whose file was replaced before the library noticed.
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(server._temp.path().join("media").join("Copy (2020).mp4"))
        .unwrap()
        .write_all(b"replaced")
        .unwrap();
    let (status, _, bytes) = server.call("GET", &file, None, Some("bytes=0-999")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(error["error"]["code"], "media_replaced");
    // Until the library notices, asking for the copy again waits for it.
    let (status, error) = server
        .json(
            "POST",
            "/api/v1/device-copies",
            json!({"media_id":server.media,"options":options(json!(["mp4"]))}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "media_replaced");
}

#[tokio::test]
async fn a_file_the_device_cannot_play_as_it_is_is_prepared_on_the_server() {
    let server = server().await;
    tokio::spawn(thelxinoe_server::device_copies::prepare(
        server.state.clone(),
    ));
    let start = json!({"media_id":server.media,"options":options(json!([]))});
    let (status, copy) = server
        .json("POST", "/api/v1/device-copies", start.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{copy}");
    assert_eq!(copy["state"], "preparing");
    let mut copy = copy;
    for _ in 0..120 {
        if copy["state"] != "preparing" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        copy = server
            .json("POST", "/api/v1/device-copies", start.clone())
            .await
            .1;
    }
    assert_eq!(copy["state"], "ready", "{copy}");
    let prepared = copy["prepared"].as_str().unwrap();
    let size = copy["size"].as_u64().unwrap();
    let file = format!(
        "/api/v1/device-copies/file?{}&prepared={prepared}",
        server.query(&server.generation)
    );
    let (status, headers, bytes) = server.call("GET", &file, None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "video/mp4");
    assert_eq!(bytes.len() as u64, size);
    assert_eq!(&bytes[4..8], b"ftyp");

    // A cancelled copy takes the prepared file with it.
    let (status, _) = server
        .json(
            "POST",
            "/api/v1/device-copies/withdraw",
            json!({"media_id":server.media,"request":false}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, bytes) = server.call("GET", &file, None, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(error["error"]["code"], "media_replaced");
}

#[tokio::test]
async fn a_device_waiting_for_a_youtube_download_leaves_its_retries_to_the_server() {
    let server = server().await;
    server.state.db.write("test.youtube", |db| {
        db.execute("INSERT INTO youtube_videos(user_id,video_id,channel_id,title,privacy,duration) VALUES('user','aaaaaaaaaaa','channel','Video','public',18)", [])?;
        db.execute("INSERT INTO youtube_download_requests(user_id,video_id,requested_at) VALUES('user','aaaaaaaaaaa',1)", [])?;
        db.execute("INSERT INTO youtube_downloads(video_id,generation,state,tools,error,retries,retry_at,requested_at,updated_at) VALUES('aaaaaaaaaaa','g','network_blocked','{}','Blocked',1,?1,1,1)", [now() + 3600])?;
        Ok(())
    }).await.unwrap();
    let start =
        json!({"media_id":"youtube:aaaaaaaaaaa","waiting":true,"options":options(json!(["mp4"]))});
    let (status, answer) = server
        .json("POST", "/api/v1/device-copies", start.clone())
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["state"], "waiting");
    let state: String = server
        .read("SELECT state||':'||retries FROM youtube_downloads")
        .await;
    assert_eq!(state, "network_blocked:1");

    // A download that won't be retried fails the copy.
    server.state.db.write("test.youtube", |db| {
        db.execute("UPDATE youtube_downloads SET state='unavailable',error='Unavailable',retry_at=NULL", [])?;
        Ok(())
    }).await.unwrap();
    let (status, error) = server.json("POST", "/api/v1/device-copies", start).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "download_failed");
    assert_eq!(error["error"]["message"], "Unavailable");
}

#[tokio::test]
async fn playing_a_device_copy_reports_progress_without_a_stream() {
    let server = server().await;
    let mut input = server.copy();
    input["position"] = json!(4.0);
    let (status, session) = server
        .json("POST", "/api/v1/device-copies/playback", input)
        .await;
    assert_eq!(status, StatusCode::OK, "{session}");
    assert_eq!(session["position"], 4.0);
    let id = session["id"].as_str().unwrap();
    let (status, accepted) = server
        .json(
            "POST",
            &format!("/api/v1/playback/{id}/progress"),
            json!({"sequence":0,"position":9.0,"state":"stopped","active_seconds":5.0}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(accepted["accepted"], true);
    assert_eq!(
        server
            .read::<f64>("SELECT position FROM edition_progress")
            .await,
        9.0
    );
    // The next session resumes there.
    let (_, session) = server
        .json("POST", "/api/v1/device-copies/playback", server.copy())
        .await;
    assert_eq!(session["position"], 9.0);

    // A copy whose media the server no longer has plays without a session.
    let mut gone = server.copy();
    gone["file_id"] = json!("missing");
    let (status, _) = server
        .json("POST", "/api/v1/device-copies/playback", gone)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn playback_away_from_the_server_is_recorded_once_and_never_over_newer_progress() {
    let server = server().await;
    let ended = now() * 1000 - 60_000;
    let mut item = server.copy();
    item["id"] = json!("6f1c1a52-8d0e-4c4b-9a0e-4c8a5b0f6a11");
    item["started_at"] = json!(ended - 20_000);
    item["ended_at"] = json!(ended);
    item["position"] = json!(17.5);
    item["active_seconds"] = json!(15.0);
    let (status, result) = server
        .json(
            "POST",
            "/api/v1/device-copies/played",
            json!({"items":[item.clone()]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["items"][0]["recorded"], true);
    assert!(server.read::<bool>("SELECT watched FROM media_state").await);
    assert_eq!(
        server
            .read::<i64>("SELECT started_at FROM playback_history")
            .await,
        (ended - 20_000) / 1000
    );
    assert_eq!(
        server
            .read::<String>("SELECT device_name||':'||state FROM playback_history")
            .await,
        "Phone:stopped"
    );
    assert_eq!(
        server
            .read::<f64>("SELECT SUM(active_seconds) FROM playback_activity")
            .await,
        15.0
    );

    // Sending it again records nothing more.
    let (_, result) = server
        .json(
            "POST",
            "/api/v1/device-copies/played",
            json!({"items":[item]}),
        )
        .await;
    assert_eq!(result["items"][0]["recorded"], false);
    assert_eq!(
        server
            .read::<i64>("SELECT COUNT(*) FROM playback_history")
            .await,
        1
    );

    // Progress the server recorded after an older offline playback stays.
    let mut older = server.copy();
    older["id"] = json!("0c7f5b1e-2d3a-4b5c-8d9e-0f1a2b3c4d5e");
    older["started_at"] = json!(ended - 600_000);
    older["ended_at"] = json!(ended - 590_000);
    older["position"] = json!(3.0);
    older["active_seconds"] = json!(10.0);
    let (_, result) = server
        .json(
            "POST",
            "/api/v1/device-copies/played",
            json!({"items":[older]}),
        )
        .await;
    assert_eq!(result["items"][0]["recorded"], true);
    assert_eq!(
        server
            .read::<f64>("SELECT position FROM edition_progress")
            .await,
        17.5
    );
    assert_eq!(
        server
            .read::<i64>("SELECT COUNT(*) FROM playback_history")
            .await,
        2
    );
    // So do when it was first and last played.
    assert_eq!(
        server
            .read::<String>("SELECT first_played_at||':'||last_played_at FROM playback_statistics")
            .await,
        format!("{}:{}", (ended - 590_000) / 1000, ended / 1000)
    );

    // Playback of media the server no longer has is dropped.
    let mut gone = server.copy();
    gone["id"] = json!("9a8b7c6d-5e4f-4a3b-8c2d-1e0f9a8b7c6d");
    gone["file_id"] = json!("missing");
    gone["started_at"] = json!(ended - 20_000);
    gone["ended_at"] = json!(ended);
    gone["position"] = json!(1.0);
    gone["active_seconds"] = json!(1.0);
    let (status, result) = server
        .json(
            "POST",
            "/api/v1/device-copies/played",
            json!({"items":[gone]}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(result["items"][0]["recorded"], false);
}
