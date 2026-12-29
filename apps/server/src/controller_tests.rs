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
