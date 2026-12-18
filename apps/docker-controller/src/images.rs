//! Removes images Thelxinoe pulled or tagged once nothing can use them again.
use super::*;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

/// Local repositories only Thelxinoe tags: release recovery points and worker images.
const TAG_REPOSITORIES: [&str; 3] = [
    "thelxinoe-recovery-server",
    "thelxinoe-recovery-controller",
    "thelxinoe-controller-worker",
];
/// A handoff can build a second router in this process; only the newest one collects.
static COLLECTOR: AtomicU64 = AtomicU64::new(0);

/// Collects a few minutes after startup, so it never competes with it, then daily.
pub(super) async fn collect_daily(runtime: Runtime) {
    let collector = COLLECTOR.fetch_add(1, Ordering::SeqCst) + 1;
    let mut wait = Duration::from_secs(10 * 60);
    loop {
        tokio::time::sleep(wait).await;
        if COLLECTOR.load(Ordering::SeqCst) != collector {
            return;
        }
        wait = Duration::from_secs(24 * 3600);
        if !accepted_writer() {
            continue;
        }
        let Ok(_guard) = runtime.0.try_lock_owned() else {
            wait = Duration::from_secs(5 * 60);
            continue;
        };
        match collect().await {
            Ok((0, _)) => (),
            Ok((count, bytes)) => println!(
                "Removed {count} unused images, freeing {} MB",
                bytes / 1_000_000
            ),
            Err((_, error)) => eprintln!("Unused image collection failed: {error}"),
        }
    }
}

/// A retiring controller leaves Docker to its successor.
fn accepted_writer() -> bool {
    let Ok(own) = std::env::var("HOSTNAME") else {
        return false;
    };
    store::read::<Deployment>(&store::root().join("desired-state.json")).is_ok_and(|d| {
        d.controller["Id"]
            .as_str()
            .is_some_and(|id| id.starts_with(&own))
    })
}

/// Removes every collectable image; returns how many went and the space they held.
async fn collect() -> Result<(usize, u64)> {
    let path = store::root().join("desired-state.json");
    if !path.is_file() {
        return Ok((0, 0));
    }
    let d: Deployment = persisted(store::read(&path))?;
    let mut keep = vec![];
    for container in engine("/containers/json?all=true")
        .await?
        .as_array()
        .ok_or_else(unavailable)?
    {
        keep.extend(
            [&container["ImageID"], &container["Image"]]
                .into_iter()
                .filter_map(Value::as_str)
                .map(str::to_owned),
        );
    }
    keep.extend(
        [&d.server["Image"], &d.controller["Image"]]
            .into_iter()
            .filter_map(Value::as_str)
            .map(str::to_owned),
    );
    keep.extend(services()?.into_iter().map(|service| service.image));
    keep.extend(updates::retained_images()?);
    keep.extend(product::retained_images(&d)?);
    keep.extend(backups::retained_images()?);
    let keep: HashSet<String> = keep.iter().map(|image| normalize(image)).collect();
    let mut owned: HashSet<String> = TAG_REPOSITORIES.iter().map(|r| (*r).to_owned()).collect();
    owned.extend(templates::TEMPLATES.iter().map(|t| normalize(t.repository)));
    owned.extend(
        product::release_references(&d)
            .iter()
            .map(|reference| repository(reference)),
    );
    let images = engine("/images/json").await?;
    let (mut count, mut bytes) = (0, 0);
    for image in collectable(&images, &keep, &owned) {
        match remove(&image).await {
            Ok(()) => {
                count += 1;
                bytes += image.size;
            }
            Err((_, error)) => eprintln!("Kept unused image {}: {error}", image.id),
        }
    }
    Ok((count, bytes))
}

#[derive(Debug, PartialEq)]
struct Removal {
    id: String,
    references: Vec<String>,
    size: u64,
}

/// Unused images whose every tag is Thelxinoe's and that came from one of its
/// repositories. Anything tagged by someone else, or never pulled by name, stays.
fn collectable(images: &Value, keep: &HashSet<String>, owned: &HashSet<String>) -> Vec<Removal> {
    let mut removals = vec![];
    for image in images.as_array().into_iter().flatten() {
        let Some(id) = image["Id"].as_str() else {
            continue;
        };
        // The containerd image store lists a reference pulled by digest among the tags.
        let mut names: Vec<&str> = ["RepoTags", "RepoDigests"]
            .iter()
            .flat_map(|field| image[*field].as_array().into_iter().flatten())
            .filter_map(Value::as_str)
            .filter(|name| !name.starts_with("<none>"))
            .collect();
        names.sort_by_key(|name| name.contains('@'));
        let mut seen = HashSet::new();
        names.retain(|name| seen.insert(*name));
        let references: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
        let tagged_by_us = names
            .iter()
            .filter(|name| !name.contains('@'))
            .all(|tag| TAG_REPOSITORIES.contains(&repository(tag).as_str()));
        if keep.contains(id)
            || references.iter().any(|r| keep.contains(&normalize(r)))
            || image["Containers"].as_i64().is_some_and(|n| n > 0)
            || !tagged_by_us
            || !references.iter().any(|r| owned.contains(&repository(r)))
        {
            continue;
        }
        removals.push(Removal {
            id: id.to_owned(),
            references,
            size: image["Size"].as_u64().unwrap_or(0),
        });
    }
    removals
}

/// Removes each name first: Docker refuses to delete by ID an image several names share.
/// It also refuses an image a container uses, which ends the attempt for that image.
async fn remove(image: &Removal) -> Result<()> {
    for name in image.references.iter().chain([&image.id]) {
        match request(reqwest::Method::DELETE, &format!("/images/{name}"), None).await {
            Ok(_) | Err((StatusCode::NOT_FOUND, _)) => (),
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn normalize(reference: &str) -> String {
    reference
        .strip_prefix("docker.io/library/")
        .or_else(|| reference.strip_prefix("docker.io/"))
        .unwrap_or(reference)
        .to_owned()
}

/// The repository a tag or digest reference names, without its tag or digest.
fn repository(reference: &str) -> String {
    let name = reference.split('@').next().unwrap_or(reference);
    let name = match name.rsplit_once(':') {
        Some((repository, tag)) if !tag.contains('/') => repository,
        _ => name,
    };
    normalize(name)
}

#[cfg(test)]
#[path = "images_tests.rs"]
mod tests;
