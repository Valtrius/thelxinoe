//! A show's seasons as its page reads them: every season counted, and the episodes of
//! the one that is open.

use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Available,
    Downloading,
    Missing,
    Unavailable,
    Upcoming,
}

fn phase(episode: &Value, now: i64) -> Phase {
    let state = episode["status"]["state"].as_str().unwrap_or_default();
    if episode["available"] == true || state == "available" {
        Phase::Available
    } else if matches!(state, "downloading" | "queued") {
        Phase::Downloading
    } else if state == "upcoming" || episode["air_date"].as_i64().is_some_and(|at| at > now) {
        Phase::Upcoming
    } else if matches!(state, "missing" | "unmonitored") {
        Phase::Missing
    } else {
        Phase::Unavailable
    }
}

#[derive(Debug, Default, PartialEq, Serialize)]
struct Summary {
    total: usize,
    watched: usize,
    available: usize,
    downloading: usize,
    /// Administrators' missing and unmonitored episodes.
    missing: usize,
    unavailable: usize,
    upcoming: usize,
    /// When its first episode airs, while none has aired yet.
    premiere: Option<i64>,
}

fn summarize(episodes: &[Value], now: i64) -> Summary {
    let mut summary = Summary {
        total: episodes.len(),
        ..Summary::default()
    };
    for episode in episodes {
        summary.watched += usize::from(watched(episode));
        *match phase(episode, now) {
            Phase::Available => &mut summary.available,
            Phase::Downloading => &mut summary.downloading,
            Phase::Missing => &mut summary.missing,
            Phase::Unavailable => &mut summary.unavailable,
            Phase::Upcoming => &mut summary.upcoming,
        } += 1;
    }
    if summary.upcoming == summary.total {
        summary.premiere = episodes.iter().filter_map(|e| e["air_date"].as_i64()).min();
    }
    summary
}

fn watched(episode: &Value) -> bool {
    episode["watched"] == true
}
fn playable(episode: &Value) -> bool {
    episode["id"].is_string() && episode["available"] == true
}
/// The one to go on with: in progress, else the first unwatched.
fn continuing<'a>(episodes: &[&'a Value]) -> Option<&'a Value> {
    let mut unwatched = episodes
        .iter()
        .copied()
        .filter(|episode| playable(episode) && !watched(episode));
    let first = unwatched.clone().next();
    unwatched
        .find(|episode| episode["position"].as_f64().is_some_and(|at| at > 0.0))
        .or(first)
}

/// The episode Play starts and the season the page opens on. Like Next up, both follow
/// the last watched episode; the season does even when its files are not here yet.
fn going_on(seasons: &[Value]) -> (Option<&Value>, Option<i64>) {
    // Specials stand outside the viewing order.
    let episodes = seasons
        .iter()
        .filter(|season| season["number"].as_i64().is_some_and(|number| number > 0))
        .flat_map(|season| season["episodes"].as_array().into_iter().flatten())
        .collect::<Vec<_>>();
    let after = episodes
        .iter()
        .rposition(|episode| watched(episode))
        .map_or(0, |last| last + 1);
    let later = &episodes[after..];
    let next = continuing(later)
        .or_else(|| continuing(&episodes))
        .or_else(|| episodes.iter().copied().find(|episode| playable(episode)));
    let season = continuing(later)
        .or(later.first().copied())
        .or(episodes.last().copied())
        .and_then(|episode| episode["season"].as_i64())
        .or_else(|| seasons.first().and_then(|season| season["number"].as_i64()));
    (next, season)
}

/// Keeps the episodes of `open`, or else of the season where watching goes on.
pub(super) fn opened(mut seasons: Vec<Value>, open: Option<i64>, now: i64) -> Value {
    let (next, resumed) = going_on(&seasons);
    let next = next.cloned();
    let open = open
        .filter(|open| seasons.iter().any(|s| s["number"].as_i64() == Some(*open)))
        .or(resumed);
    for season in &mut seasons {
        let summary = summarize(
            season["episodes"].as_array().map_or(&[], Vec::as_slice),
            now,
        );
        season["summary"] = json!(summary);
        if season["number"].as_i64() != open {
            season["episodes"] = Value::Null;
        }
    }
    json!({"seasons":seasons,"next":next})
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn episode(state: Option<&str>, extra: Value) -> Value {
        let mut value = json!({"id":null,"season":2,"available":false,"watched":false,
            "position":null,"air_date":NOW-86400,"status":state.map(|state| json!({"state":state}))});
        for (key, field) in extra.as_object().unwrap() {
            value[key] = field.clone();
        }
        value
    }
    /// `sSE`: episode E of season S. `here` has a file, `absent` does not.
    fn here(id: &str, extra: Value) -> Value {
        let mut value = episode(None, extra);
        value["id"] = json!(id);
        value["season"] = json!(id[1..2].parse::<i64>().unwrap());
        value["available"] = json!(true);
        value
    }
    fn absent(id: &str) -> Value {
        let mut value = here(id, json!({}));
        value["id"] = Value::Null;
        value["available"] = json!(false);
        value
    }
    fn seasons(lists: Vec<Vec<Value>>) -> Vec<Value> {
        lists
            .into_iter()
            .map(|episodes| json!({"number":episodes[0]["season"],"episodes":episodes}))
            .collect()
    }
    fn goes_on(lists: Vec<Vec<Value>>) -> (Option<String>, Option<i64>) {
        let seasons = seasons(lists);
        let (next, season) = going_on(&seasons);
        (
            next.and_then(|next| next["id"].as_str()).map(str::to_owned),
            season,
        )
    }
    fn expected(id: &str, season: i64) -> (Option<String>, Option<i64>) {
        (Some(id.to_owned()), Some(season))
    }

    #[test]
    fn a_summary_counts_each_episode_once_and_dates_an_unaired_season() {
        let summary = summarize(
            &[
                episode(Some("missing"), json!({"watched":true,"available":true})),
                episode(Some("available"), json!({"watched":true})),
                episode(Some("downloading"), json!({})),
                episode(Some("queued"), json!({})),
                episode(Some("missing"), json!({})),
                episode(Some("unmonitored"), json!({})),
                episode(Some("unmonitored"), json!({"air_date":NOW+60})),
                episode(Some("upcoming"), json!({"air_date":null})),
                episode(Some("unavailable"), json!({})),
                episode(None, json!({"air_date":null})),
            ],
            NOW,
        );
        assert_eq!(
            summary,
            Summary {
                total: 10,
                watched: 2,
                available: 2,
                downloading: 2,
                missing: 2,
                unavailable: 2,
                upcoming: 2,
                premiere: None,
            }
        );
        let unaired = summarize(
            &[
                episode(Some("upcoming"), json!({"air_date":NOW+200})),
                episode(Some("upcoming"), json!({"air_date":NOW+100})),
                episode(Some("upcoming"), json!({"air_date":null})),
            ],
            NOW,
        );
        assert_eq!(unaired.premiere, Some(NOW + 100));
    }

    #[test]
    fn watching_goes_on_after_the_last_watched_episode() {
        let none = || json!({});
        let played = || json!({"watched":true});
        let started = || json!({"position":300});
        // Nothing watched: the first episode with a file.
        assert_eq!(
            goes_on(vec![
                vec![absent("s11"), absent("s12")],
                vec![here("s21", none())]
            ]),
            expected("s21", 2)
        );
        // Past the episodes the last watched one skipped.
        assert_eq!(
            goes_on(vec![
                vec![
                    here("s11", none()),
                    here("s12", started()),
                    here("s13", played())
                ],
                vec![here("s21", none())]
            ]),
            expected("s21", 2)
        );
        // The one in progress comes before an earlier unwatched one.
        assert_eq!(
            goes_on(vec![
                vec![
                    here("s11", played()),
                    here("s12", none()),
                    here("s13", started())
                ],
                vec![here("s21", none())]
            ]),
            expected("s13", 1)
        );
        // Over an absent episode to the next one with a file.
        assert_eq!(
            goes_on(vec![
                vec![here("s11", played()), absent("s12")],
                vec![here("s21", none())]
            ]),
            expected("s21", 2)
        );
        // The next season opens before its files are here, while Play looks back.
        assert_eq!(
            goes_on(vec![
                vec![here("s11", started()), here("s12", played())],
                vec![absent("s21")]
            ]),
            expected("s11", 2)
        );
        // Everything watched: the last season, and Play restarts.
        assert_eq!(
            goes_on(vec![
                vec![here("s11", played())],
                vec![here("s21", played())]
            ]),
            expected("s11", 2)
        );
        // Specials stay out of the order.
        assert_eq!(
            goes_on(vec![vec![absent("s11")], vec![here("s01", played())]]),
            (None, Some(1))
        );
        assert_eq!(goes_on(vec![vec![here("s01", none())]]), (None, Some(0)));
        assert_eq!(goes_on(vec![]), (None, None));
    }

    #[test]
    fn only_the_open_season_carries_its_episodes() {
        let list = || {
            seasons(vec![
                vec![here("s11", json!({}))],
                vec![here("s21", json!({}))],
            ])
        };
        let carrying = |value: &Value| {
            value["seasons"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|season| season["episodes"].is_array())
                .map(|season| season["number"].as_i64().unwrap())
                .collect::<Vec<_>>()
        };
        let value = opened(list(), Some(2), NOW);
        assert_eq!(carrying(&value), [2]);
        assert_eq!(value["next"]["id"], "s11");
        assert_eq!(value["seasons"][0]["summary"]["available"], 1);
        // A season that is gone gives way to where watching goes on.
        assert_eq!(carrying(&opened(list(), Some(9), NOW)), [1]);
        assert_eq!(carrying(&opened(list(), None, NOW)), [1]);
    }
}
