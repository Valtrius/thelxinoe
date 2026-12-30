//! Files the server converts for device copies, one at a time. They live in memory and in
//! the media folder only: a restart forgets them, and the devices ask again.
use crate::{AppState, config::Config, work_queue::Rank};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use thelxinoe_playback::{Encoding, Options, Source};
use tokio::sync::Notify;

/// How long a prepared file waits for its device to come back for it.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a file stays once its device received its end.
const KEPT_FETCHED: Duration = Duration::from_secs(10 * 60);

/// Where the preparation of a device copy stands.
pub(super) enum Prepared {
    /// Waiting for its turn or under way: the share of the media written, once known.
    Preparing(Option<f64>),
    Ready {
        id: String,
        size: u64,
    },
    Failed(String),
}

enum Stage {
    Queued,
    Running(f64),
    Ready(u64),
    Failed(String),
}
struct Job {
    id: String,
    user: String,
    source: Source,
    options: Options,
    mode: &'static str,
    encoding: Encoding,
    stage: Stage,
    used: Instant,
    fetched: bool,
}
impl Job {
    fn path(&self, root: &Path) -> PathBuf {
        root.join(format!("{}.mp4", self.id))
    }
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.used) > if self.fetched { KEPT_FETCHED } else { KEPT }
    }
}

pub struct Preparations {
    root: PathBuf,
    /// By user, file and conversion.
    jobs: Mutex<HashMap<String, Job>>,
    wake: Notify,
    /// Stops the preparation under way, by its ID.
    running: Mutex<Option<(String, tokio::task::AbortHandle)>>,
}
impl Preparations {
    pub fn open(config: &Config) -> Self {
        // Whole films don't fit every cache disk, which may be a small SSD.
        let root = config
            .media
            .join(thelxinoe_catalog::WORK)
            .join("device-copies");
        // Nothing in it outlives the server. Up to 0.0.43 it was in the cache.
        for stale in [&root, &config.cache.join("device-copies")] {
            if let Err(error) = std::fs::remove_dir_all(stale)
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(folder = %stale.display(), %error, "Old device copies could not be removed");
            }
        }
        Self {
            root,
            jobs: Mutex::default(),
            wake: Notify::new(),
            running: Mutex::default(),
        }
    }

    /// The file `user` receives of `source`, as `mode` converts it for `options` with
    /// `encoding`: queued for preparation the first time it is asked for.
    pub(super) fn prepare(
        &self,
        user: &str,
        source: &Source,
        options: &Options,
        mode: &'static str,
        encoding: Encoding,
    ) -> Prepared {
        let key = format!(
            "{user}\n{}\n{}\n{mode}\n{}",
            source.id,
            source.generation,
            serde_json::to_string(options).unwrap_or_default()
        );
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.entry(key.clone()).or_insert_with(|| {
            self.wake.notify_one();
            Job {
                id: thelxinoe_core::id(),
                user: user.to_owned(),
                source: source.clone(),
                options: options.clone(),
                mode,
                encoding,
                stage: Stage::Queued,
                used: Instant::now(),
                fetched: false,
            }
        });
        job.used = Instant::now();
        match &job.stage {
            Stage::Queued => Prepared::Preparing(None),
            Stage::Running(seconds) => Prepared::Preparing(
                (*seconds > 0.0).then(|| (seconds / source.duration()).clamp(0.0, 1.0)),
            ),
            Stage::Ready(size) => Prepared::Ready {
                id: job.id.clone(),
                size: *size,
            },
            // Told once: asking again prepares it again.
            Stage::Failed(error) => {
                let error = error.clone();
                jobs.remove(&key);
                Prepared::Failed(error)
            }
        }
    }

    /// The prepared file `id` of `user`, from `source`, read up to byte `end`, or to its end.
    pub(super) fn file(
        &self,
        user: &str,
        id: &str,
        source: &Source,
        end: Option<u64>,
    ) -> Option<PathBuf> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.values_mut().find(|job| {
            job.id == id
                && job.user == user
                && job.source.id == source.id
                && job.source.generation == source.generation
                && matches!(job.stage, Stage::Ready(_))
        })?;
        let Stage::Ready(size) = job.stage else {
            return None;
        };
        job.used = Instant::now();
        job.fetched |= end.is_none_or(|end| end + 1 >= size);
        Some(job.path(&self.root))
    }

    /// Drops what `user` had prepared of `media`, stopping its preparation.
    pub(super) fn withdraw(&self, user: &str, media: &str) {
        self.drop_where(|job| job.user == user && job.source.media_id == media);
    }

    /// Drops the preparations `policy` no longer allows; their devices are told on asking again.
    pub(crate) fn enforce(&self, policy: &crate::transcoding::Policy) {
        self.drop_where(|job| policy.check(job.encoding).is_err());
    }

    fn drop_where(&self, dropped: impl Fn(&Job) -> bool) {
        let removed: Vec<String> = {
            let mut jobs = self.jobs.lock().unwrap();
            let keys: Vec<String> = jobs
                .iter()
                .filter(|(_, job)| dropped(job))
                .map(|(key, _)| key.clone())
                .collect();
            keys.iter()
                .filter_map(|key| jobs.remove(key))
                .map(|job| job.id)
                .collect()
        };
        self.stop(&removed);
    }

    fn stop(&self, ids: &[String]) {
        if let Some((id, task)) = &*self.running.lock().unwrap()
            && ids.contains(id)
        {
            task.abort();
        }
        for id in ids {
            self.remove_files(id);
        }
    }

    fn withdraw_id(&self, id: &str) {
        self.drop_where(|job| job.id == id);
    }

    fn remove_files(&self, id: &str) {
        let _ = std::fs::remove_file(self.root.join(format!("{id}.mp4")));
        let _ = std::fs::remove_file(self.root.join(format!("{id}.part.mp4")));
    }

    /// Forgets what no device came back for.
    fn expire(&self) {
        let now = Instant::now();
        self.drop_where(|job| job.expired(now));
    }

    /// The next queued preparation, now running.
    fn next(&self) -> Option<(String, Source, Options, &'static str, Encoding)> {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs
            .values_mut()
            .filter(|job| matches!(job.stage, Stage::Queued))
            .min_by_key(|job| job.used)?;
        job.stage = Stage::Running(0.0);
        Some((
            job.id.clone(),
            job.source.clone(),
            job.options.clone(),
            job.mode,
            job.encoding,
        ))
    }

    fn wanted(&self, id: &str) -> bool {
        self.jobs.lock().unwrap().values().any(|job| job.id == id)
    }

    /// Whether the preparation `id` is still wanted.
    fn update(&self, id: &str, stage: Stage) -> bool {
        let mut jobs = self.jobs.lock().unwrap();
        let job = jobs.values_mut().find(|job| job.id == id);
        let wanted = job.is_some();
        if let Some(job) = job {
            job.stage = stage;
        }
        wanted
    }
}

/// Prepares the files devices asked for, one at a time.
pub async fn run(state: AppState) -> anyhow::Result<()> {
    let preparations = state.device_preparations.clone();
    loop {
        preparations.expire();
        let Some((id, source, options, mode, encoding)) = preparations.next() else {
            let _ =
                tokio::time::timeout(Duration::from_secs(60), preparations.wake.notified()).await;
            continue;
        };
        // Queued before the policy changed.
        if state.transcoding.read().await.check(encoding).is_err() {
            preparations.withdraw_id(&id);
            continue;
        }
        let mut task = {
            let mut running = preparations.running.lock().unwrap();
            // Withdrawn since it was claimed: nothing would abort it.
            if !preparations.wanted(&id) {
                continue;
            }
            let task = tokio::spawn(prepare(state.clone(), id.clone(), source, options, mode));
            *running = Some((id.clone(), task.abort_handle()));
            task
        };
        // Files fetched meanwhile go on expiring while it runs.
        let result = loop {
            tokio::select! {
                result = &mut task => break result,
                () = tokio::time::sleep(Duration::from_secs(60)) => preparations.expire(),
            }
        };
        *preparations.running.lock().unwrap() = None;
        let wanted = match result {
            Ok(Ok(size)) => preparations.update(&id, Stage::Ready(size)),
            Ok(Err(error)) => {
                tracing::warn!(%error, "A device copy could not be prepared");
                preparations.update(&id, Stage::Failed(error.to_string()))
            }
            Err(_) => false,
        };
        // Withdrawn while it ran: what it wrote outlived the withdrawal's cleanup.
        if !wanted {
            preparations.remove_files(&id);
        }
    }
}

async fn prepare(
    state: AppState,
    id: String,
    source: Source,
    options: Options,
    mode: &'static str,
) -> anyhow::Result<u64> {
    let preparations = &state.device_preparations;
    let part = preparations.root.join(format!("{id}.part.mp4"));
    let turn = state.work.join(Rank::DeviceCopy);
    turn.first().await;
    if let Err(error) = tokio::fs::create_dir_all(&preparations.root).await {
        tracing::warn!(folder = %preparations.root.display(), %error, "The device copy folder can't be created");
        anyhow::bail!("The server can't write to its media folder");
    }
    let progress = {
        let preparations = preparations.clone();
        let id = id.clone();
        move |seconds: f64| {
            preparations.update(&id, Stage::Running(seconds));
            turn.is_first()
        }
    };
    let converted = state
        .playback
        .convert_for_device(&id, &source, &options, mode, &part, &progress)
        .await;
    if let Err(error) = converted {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(error);
    }
    // A file replaced meanwhile mixed two files.
    if source.validate().await.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        anyhow::bail!("The file changed on the server while it was prepared");
    }
    let file = preparations.root.join(format!("{id}.mp4"));
    tokio::fs::rename(&part, &file).await?;
    Ok(tokio::fs::metadata(&file).await?.len())
}
