//! YouTube signs media addresses for the IP address that extracted them, and
//! it may block one address family while serving the other. Each attempt pins
//! one family from extraction through every later media connection.
use crate::{AppState, error::ApiError};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fmt,
    future::Future,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    Ipv4,
    Ipv6,
}
impl Family {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ipv4 => "ipv4",
            Self::Ipv6 => "ipv6",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Ipv4 => "IPv4",
            Self::Ipv6 => "IPv6",
        }
    }
    fn other(self) -> Self {
        match self {
            Self::Ipv4 => Self::Ipv6,
            Self::Ipv6 => Self::Ipv4,
        }
    }
    /// The yt-dlp option selecting this family.
    pub fn flag(self) -> &'static str {
        match self {
            Self::Ipv4 => "--force-ipv4",
            Self::Ipv6 => "--force-ipv6",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Mode {
    #[default]
    Auto,
    Ipv4,
    Ipv6,
}
impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ipv4 => "ipv4",
            Self::Ipv6 => "ipv6",
        }
    }
    pub fn parse(value: &str) -> Self {
        match value {
            "ipv4" => Self::Ipv4,
            "ipv6" => Self::Ipv6,
            _ => Self::Auto,
        }
    }
}

/// An address family that answers at all does so well within this.
const CONNECTION: Duration = Duration::from_secs(3);
/// How long the settings page reuses a connection test, as every saved setting reloads it.
const TESTED: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct Runtime {
    /// Automatic selection starts with IPv4 and keeps the family that last worked.
    ipv6_first: AtomicBool,
    /// The families YouTube blocked when they were last used.
    blocked: [AtomicBool; 2],
    tested: [Mutex<Option<(Instant, bool)>>; 2],
    pub(super) egress: super::egress::Egress,
}
impl Runtime {
    /// A family can have a route, or even an address, and still not reach YouTube.
    async fn connects(&self, family: Family) -> bool {
        let connected = tokio::time::timeout(
            CONNECTION,
            super::egress::connect("www.youtube.com", family),
        )
        .await
        .is_ok_and(|stream| stream.is_some());
        *self.tested[family as usize].lock().unwrap() = Some((Instant::now(), connected));
        connected
    }
    async fn recently_connects(&self, family: Family) -> bool {
        let tested = *self.tested[family as usize].lock().unwrap();
        match tested {
            Some((at, connected)) if at.elapsed() < TESTED => connected,
            _ => self.connects(family).await,
        }
    }
    fn worked(&self, family: Family) {
        self.ipv6_first
            .store(family == Family::Ipv6, Ordering::Relaxed);
        self.blocked[family as usize].store(false, Ordering::Relaxed);
    }
    fn order(&self, mode: Mode) -> Vec<Family> {
        match mode {
            Mode::Ipv4 => vec![Family::Ipv4],
            Mode::Ipv6 => vec![Family::Ipv6],
            Mode::Auto if self.ipv6_first.load(Ordering::Relaxed) => {
                vec![Family::Ipv6, Family::Ipv4]
            }
            Mode::Auto => vec![Family::Ipv4, Family::Ipv6],
        }
    }

    async fn attempt<T, E, C, Connected, F, Fut>(
        &self,
        families: Vec<Family>,
        connects: C,
        verdict: impl Fn(&E) -> Verdict,
        mut run: F,
    ) -> Result<(T, Family), Refused<E>>
    where
        C: Fn(Family) -> Connected,
        Connected: Future<Output = bool>,
        F: FnMut(Family) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let mut blocked = Vec::new();
        for &family in &families {
            if !connects(family).await {
                tracing::warn!(family = family.as_str(), "YouTube could not be reached");
                continue;
            }
            match run(family).await {
                Ok(value) => {
                    self.worked(family);
                    return Ok((value, family));
                }
                Err(error) => match verdict(&error) {
                    Verdict::Blocked => {
                        self.blocked[family as usize].store(true, Ordering::Relaxed);
                        blocked.push(family);
                    }
                    Verdict::Inconclusive if !blocked.is_empty() => {}
                    _ => return Err(Refused::Attempt(error)),
                },
            }
        }
        Err(Refused::Network(Barrier { families, blocked }))
    }
}

/// What a failed attempt says about the family it used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Blocked,
    /// Another family would fail the same way.
    Final,
    /// The failure may come from the network, so it doesn't outweigh an earlier block.
    Inconclusive,
}
impl Verdict {
    pub fn of(code: &str) -> Self {
        match code {
            "network_blocked" => Self::Blocked,
            "unavailable" | "extractor_authentication_required" => Self::Final,
            _ => Self::Inconclusive,
        }
    }
}

/// Why no family got through to YouTube.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Barrier {
    families: Vec<Family>,
    blocked: Vec<Family>,
}
impl fmt::Display for Barrier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.blocked.as_slice(), self.families.as_slice()) {
            ([], [family]) => write!(
                f,
                "This server can't connect to YouTube over {}",
                family.label()
            ),
            ([], _) => write!(f, "This server can't connect to YouTube"),
            ([family], [_]) => write!(
                f,
                "YouTube is blocking this server's {} address",
                family.label()
            ),
            ([family], _) => write!(
                f,
                "YouTube is blocking this server's {} address, and its {} connection isn't working",
                family.label(),
                family.other().label()
            ),
            _ => write!(
                f,
                "YouTube is blocking this server's IPv4 and IPv6 addresses"
            ),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused<E> {
    Network(Barrier),
    Attempt(E),
}
impl From<Refused<ApiError>> for ApiError {
    fn from(refused: Refused<ApiError>) -> Self {
        match refused {
            Refused::Attempt(error) => error,
            Refused::Network(barrier) => Self(
                StatusCode::CONFLICT,
                if barrier.blocked.is_empty() {
                    "network_unavailable"
                } else {
                    "network_blocked"
                },
                barrier.to_string(),
            ),
        }
    }
}

/// The families to attempt, in order.
pub(crate) async fn families(state: &AppState) -> anyhow::Result<Vec<Family>> {
    let mode = super::storage::configuration(&state.db).await?.2;
    Ok(state.online.network.order(mode))
}

/// The families to attempt that reach YouTube, in order.
pub(crate) async fn connected(state: &AppState) -> anyhow::Result<Vec<Family>> {
    let mut connected = Vec::new();
    for family in families(state).await? {
        if state.online.network.connects(family).await {
            connected.push(family);
        }
    }
    Ok(connected)
}

/// Runs one attempt per family that reaches YouTube. Only YouTube's network block moves on
/// to the next family; other failures would repeat, so they are returned at once.
pub(crate) async fn attempt<T, E, F, Fut>(
    state: &AppState,
    families: Vec<Family>,
    verdict: impl Fn(&E) -> Verdict,
    run: F,
) -> Result<(T, Family), Refused<E>>
where
    F: FnMut(Family) -> Fut,
    Fut: Future<Output = Result<T, E>>,
{
    let network = &state.online.network;
    network
        .attempt(families, |family| network.connects(family), verdict, run)
        .await
}

pub(crate) async fn status(state: &AppState, mode: Mode) -> Value {
    let network = &state.online.network;
    let (ipv4, ipv6) = tokio::join!(
        network.recently_connects(Family::Ipv4),
        network.recently_connects(Family::Ipv6)
    );
    describe(network, mode, [ipv4, ipv6])
}

fn describe(network: &Runtime, mode: Mode, connected: [bool; 2]) -> Value {
    let condition = |family: Family| {
        if !connected[family as usize] {
            "unreachable"
        } else if network.blocked[family as usize].load(Ordering::Relaxed) {
            "blocked"
        } else {
            "working"
        }
    };
    let current = network
        .order(mode)
        .into_iter()
        .find(|family| connected[*family as usize])
        .map(Family::as_str);
    json!({"ipv4":condition(Family::Ipv4),"ipv6":condition(Family::Ipv6),"current":current})
}

#[cfg(test)]
mod tests {
    use super::*;
    use Family::{Ipv4, Ipv6};

    /// Attempts `families`, of which `connected` reach YouTube, each ending with its outcome.
    async fn attempt(
        network: &Runtime,
        mode: Mode,
        connected: &[Family],
        outcome: impl Fn(Family) -> Result<(), &'static str>,
    ) -> (Result<Family, Refused<&'static str>>, Vec<Family>) {
        let ran = Mutex::new(Vec::new());
        let result = network
            .attempt(
                network.order(mode),
                |family| std::future::ready(connected.contains(&family)),
                |code: &&str| Verdict::of(code),
                |family| {
                    ran.lock().unwrap().push(family);
                    std::future::ready(outcome(family))
                },
            )
            .await
            .map(|((), family)| family);
        (result, ran.into_inner().unwrap())
    }
    fn barrier(result: Result<Family, Refused<&'static str>>) -> String {
        match result {
            Err(Refused::Network(barrier)) => barrier.to_string(),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn automatic_selection_keeps_the_family_that_last_worked() {
        let network = Runtime::default();
        let (result, ran) = attempt(&network, Mode::Auto, &[Ipv4, Ipv6], |family| {
            if family == Ipv4 {
                Err("network_blocked")
            } else {
                Ok(())
            }
        })
        .await;
        assert_eq!((result, ran), (Ok(Ipv6), vec![Ipv4, Ipv6]));
        let (result, ran) = attempt(&network, Mode::Auto, &[Ipv4, Ipv6], |_| Ok(())).await;
        assert_eq!((result, ran), (Ok(Ipv6), vec![Ipv6]));
    }

    #[tokio::test]
    async fn a_family_that_does_not_answer_is_skipped() {
        let network = Runtime::default();
        let (result, ran) = attempt(&network, Mode::Auto, &[Ipv6], |_| Ok(())).await;
        assert_eq!((result, ran), (Ok(Ipv6), vec![Ipv6]));
        let (result, ran) = attempt(&network, Mode::Auto, &[], |_| Ok(())).await;
        assert_eq!(barrier(result), "This server can't connect to YouTube");
        assert_eq!(ran, []);
    }

    #[tokio::test]
    async fn a_configured_family_never_falls_back() {
        let network = Runtime::default();
        let (result, ran) = attempt(&network, Mode::Ipv6, &[Ipv4], |_| Ok(())).await;
        assert_eq!(
            barrier(result),
            "This server can't connect to YouTube over IPv6"
        );
        assert_eq!(ran, []);
        let blocked = |_| Err("network_blocked");
        let (result, ran) = attempt(&network, Mode::Ipv4, &[Ipv4, Ipv6], blocked).await;
        assert_eq!(
            barrier(result),
            "YouTube is blocking this server's IPv4 address"
        );
        assert_eq!(ran, [Ipv4]);
        assert_eq!(Mode::parse("ipv6"), Mode::Ipv6);
        assert_eq!(Mode::parse("unknown"), Mode::Auto);
    }

    #[tokio::test]
    async fn a_block_outlasts_a_fallback_that_says_nothing_about_the_video() {
        let network = Runtime::default();
        let fallback = |code: &'static str| {
            move |family| {
                Err(if family == Ipv4 {
                    "network_blocked"
                } else {
                    code
                })
            }
        };
        let both = [Ipv4, Ipv6];
        let expected =
            "YouTube is blocking this server's IPv4 address, and its IPv6 connection isn't working";
        let (failed, _) = attempt(&network, Mode::Auto, &both, fallback("extraction_failed")).await;
        assert_eq!(barrier(failed), expected);
        let (silent, _) = attempt(&network, Mode::Auto, &[Ipv4], fallback("unused")).await;
        assert_eq!(barrier(silent), expected);
        let (blocked, _) = attempt(&network, Mode::Auto, &both, fallback("network_blocked")).await;
        assert_eq!(
            barrier(blocked),
            "YouTube is blocking this server's IPv4 and IPv6 addresses"
        );
        let (video, _) = attempt(&network, Mode::Auto, &both, fallback("unavailable")).await;
        assert_eq!(video, Err(Refused::Attempt("unavailable")));
    }

    #[tokio::test]
    async fn only_a_block_moves_on_to_the_other_family() {
        let network = Runtime::default();
        let failed = |_| Err("extraction_failed");
        let (result, ran) = attempt(&network, Mode::Auto, &[Ipv4, Ipv6], failed).await;
        assert_eq!(result, Err(Refused::Attempt("extraction_failed")));
        assert_eq!(ran, [Ipv4]);
    }

    #[tokio::test]
    async fn the_settings_tell_a_blocked_family_from_a_silent_one() {
        let network = Runtime::default();
        assert_eq!(
            describe(&network, Mode::Auto, [true, false]),
            json!({"ipv4":"working","ipv6":"unreachable","current":"ipv4"})
        );
        let blocked = |_| Err("network_blocked");
        let _ = attempt(&network, Mode::Auto, &[Ipv4], blocked).await;
        assert_eq!(
            describe(&network, Mode::Auto, [true, true])["ipv4"],
            "blocked"
        );
        assert_eq!(
            describe(&network, Mode::Ipv6, [true, false])["current"],
            Value::Null
        );
        let _ = attempt(&network, Mode::Auto, &[Ipv4], |_| Ok(())).await;
        assert_eq!(
            describe(&network, Mode::Auto, [true, true])["ipv4"],
            "working"
        );
    }
}
