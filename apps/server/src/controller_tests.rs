use super::*;
use crate::test_support::fixture;
use serde_json::json;

#[tokio::test]
async fn a_failure_tells_an_unknown_outcome_from_contention_and_refusal() {
    let (_temp, state, _cookie) = fixture().await;
    let failure = async |reply| {
        scripted::FAILURE
            .scope(reply, send(&state, "/backups", json!({})))
            .await
            .unwrap_err()
    };
    for (status, text, expected, unsettled) in [
        (503, "Docker is not reachable", Failure::Unavailable, true),
        (
            423,
            "Another Docker operation is active",
            Failure::Contended,
            true,
        ),
        // An older controller answers contention like any conflict.
        (
            409,
            "Another Docker operation is active",
            Failure::Contended,
            true,
        ),
        (
            409,
            "Service requires recovery before an update",
            Failure::Refused,
            false,
        ),
        (412, "The evidence changed", Failure::Changed, false),
        (404, "Backup not found", Failure::Missing, false),
        (400, "Invalid identity", Failure::Refused, false),
    ] {
        let error = failure(Some((StatusCode::from_u16(status).unwrap(), text))).await;
        assert_eq!(error.failure, expected, "{status} {text}");
        assert_eq!(error.unsettled(), unsettled, "{status} {text}");
    }
    let lost = failure(None).await;
    assert_eq!(lost.failure, Failure::Unanswered);
    assert!(lost.unsettled());
}

#[cfg(unix)]
#[tokio::test]
async fn slow_evidence_is_asked_for_again_and_not_mistaken_for_a_missing_controller() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (_temp, state, _cookie) = fixture().await;
    let absent = docker(&state, "containers").await.unwrap_err().message;
    assert!(absent.contains("can't reach"), "{absent}");
    let listener = tokio::net::UnixListener::bind(&state.config.controller_socket).unwrap();
    // Each timeout passes at once.
    tokio::time::pause();
    let controller = async {
        let mut unanswered = Vec::new();
        for answer in [false, true, false, false] {
            let (mut connection, _) = listener.accept().await.unwrap();
            if answer {
                let _ = connection.read(&mut [0; 1024]).await.unwrap();
                connection
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n[]")
                    .await
                    .unwrap();
            }
            unanswered.push(connection);
        }
        unanswered
    };
    let reads = async {
        assert_eq!(docker(&state, "containers").await.unwrap(), json!([]));
        docker(&state, "containers").await.unwrap_err()
    };
    let (_connections, late) = tokio::join!(controller, reads);
    assert_eq!(late.failure, Failure::Unanswered);
    assert!(late.message.contains("too long"), "{}", late.message);
}
