# Thelxinoe

[![CI](https://github.com/Valtrius/thelxinoe/actions/workflows/ci.yml/badge.svg?branch=develop)](https://github.com/Valtrius/thelxinoe/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![GitHub stars](https://img.shields.io/github/stars/Valtrius/thelxinoe)](https://github.com/Valtrius/thelxinoe/stargazers)
[![GitHub issues](https://img.shields.io/github/issues/Valtrius/thelxinoe)](https://github.com/Valtrius/thelxinoe/issues)
[![Rust](https://img.shields.io/badge/Rust-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Svelte](https://img.shields.io/badge/Svelte-FF3E00?logo=svelte&logoColor=white)](https://svelte.dev/)

Self-hosted movies, shows, music, YouTube, Twitch and Kick. Rust server, Svelte web app (PWA) and desktop app for Windows and Fedora. [MIT](LICENSE); bundled components keep their own licenses ([notices](THIRD_PARTY_NOTICES.md)).

## Start using Thelxinoe

### Set up the server

Thelxinoe is in **alpha**: expect bugs, and an alpha may occasionally ask you to reset its data. Keep it on your local network, or behind an HTTPS reverse proxy (see [HTTPS](docs/OPERATIONS.md#https-and-jellyfin-client-access)).

1. On your media host, use Docker with Linux x86-64 containers. In an empty folder, download the latest release's Compose file and settings:

   ```sh
   curl -L -o compose.yaml https://github.com/Valtrius/thelxinoe/releases/latest/download/compose.yaml
   curl -L -o .env https://github.com/Valtrius/thelxinoe/releases/latest/download/env.example
   ```

2. Edit `.env`. Replace the IDs with your media account's numeric IDs (`id -u <user>` / `id -g <user>`) and adjust the example paths:

   ```dotenv
   THELXINOE_UID=<PUID>
   THELXINOE_GID=<PGID>
   THELXINOE_STATE_ROOT=/tank/appdata/thelxinoe
   THELXINOE_MEDIA_ROOT=/tank/media
   THELXINOE_BACKUP_ROOT=/tank/backups/thelxinoe
   THELXINOE_LISTEN=0.0.0.0
   ```

3. Create `server` and `cache` under the state root, the backup directory, and `movies`, `tv`, `music`, `downloads` and `youtube` (downloaded YouTube videos) under the media root. Grant the account read/write access; UID/GID settings do not change existing ownership. Keep state/backups outside media. For existing media services, keep their paths and prepare shared network access below.
4. Run `docker compose up -d --wait`. Open `http://<server-IP>:8484` and create the administrator right away: the first account created on a new server is the administrator.

To transcode video on an Intel GPU, give the server its render node and the node's group, `<RENDER_GID>` from `stat -c %g /dev/dri/renderD128`, in `compose.override.yaml` beside `compose.yaml`, run `docker compose up -d`, then turn on **Settings → Server → Hardware video transcoding**:

```yaml
services:
  server:
    devices:
      - /dev/dri/renderD128:/dev/dri/renderD128
    group_add:
      - '<RENDER_GID>'
```

Thelxinoe updates itself: **Settings → Server** installs new releases automatically in a nightly maintenance window, or on request. The window's hours follow the server default timezone, UTC until you change it. Keep `THELXINOE_SERVER_IMAGE` and `THELXINOE_CONTROLLER_IMAGE` unset: updates rely on the `latest` tags, and a pinned version comes back with the next `docker compose up -d`. To update by hand, or to repair an installation that missed updates, run `docker compose pull && docker compose up -d`; it always installs the latest release. After editing `.env` or `compose.override.yaml`, run `docker compose up -d`. The controller adopts recreated containers as the same deployment; pointing Thelxinoe at a different state folder starts a different deployment.

The desktop app for Windows is on the [releases page](https://github.com/Valtrius/thelxinoe/releases/latest). It is not code-signed, so Windows SmartScreen asks first: choose **More info → Run anyway**. The app keeps itself up to date.

On Fedora 45, install the desktop app with its update repository:

```sh
sudo dnf install https://github.com/Valtrius/thelxinoe/releases/latest/download/thelxinoe.x86_64.rpm
```

The desktop app plays videos with MPV. Install it in **Settings → MPV**; the app then keeps it up to date too.

To build the server from source instead, run `docker compose up --build -d` from the repository.

### Install media services that do not exist yet

1. Open **Settings → Media services**, select a service, and use **Install and own it → Install …**. Choose an unused local port. Thelxinoe creates its container and configuration.
2. Install **NZBGet** for Usenet downloads, **Prowlarr** for indexers, and **Radarr** for movies or **Sonarr** for shows. **Lidarr**, **Bazarr**, **Seerr** and **Recyclarr** are optional.
3. Open services through their Thelxinoe links. Add your Usenet provider in NZBGet and indexers in Prowlarr. Review Radarr/Sonarr acquisition defaults and check **Download clients**, Prowlarr's **Applications**, and Bazarr's **Media managers** connections.
4. Use the library pages for playback. Install Seerr to search and request movies/shows from **Discover**; with Lidarr, its **Music** tab requests albums. Configure **Settings → Backups** and keep a copy off the server.

## Bring existing services to Thelxinoe

Each media service is in one of two stages:

- **Connected**: someone else runs the service and Thelxinoe only validates it: its container identity, health, version and API key. It never writes to the service, opens it, links it or manages its container. Requests, downloads, library sync, service links and backups need an Owned service.
- **Owned**: Thelxinoe runs and manages the service's container, either because you installed it here or because you took ownership of a Connected one. An ownership transfer never reuses the original container: Thelxinoe stops the original, copies its configuration and runs a replacement.

### 1. Check compatibility

- Use the same Docker engine as Thelxinoe and a stable Linux x86-64 release no older than the tested minimum: Radarr 6.4.4.10685, Sonarr 4.0.20.3014, Lidarr 3.1.0.4875, Bazarr 1.6.2, Prowlarr 2.6.5.5623 and NZBGet 26.3 (LinuxServer images), Seerr 3.5.0 (`ghcr.io/seerr-team/seerr` or `seerr/seerr`) and Recyclarr 8.7.2. A newer release of the same major version is kept; an older supported build is upgraded to the tested image, which the review shows. Preview, development and other major versions are refused.
- `/config` (Seerr's configuration folder, Recyclarr's `/config`) must be its own host folder or Docker volume, used by no other container and not overlapping media or Thelxinoe's storage. Media and download folders are kept in place and never copied. Other writable folders, privileged or host-namespace containers, containers sharing another container's network (such as a VPN), Docker socket mounts, auto-remove (`--rm`) containers and unsupported environment or startup options are refused with the reason.
- The original must be running, idle and reachable with its API key.
- The replacement runs as Thelxinoe's `THELXINOE_UID`/`THELXINOE_GID`. Only the copied configuration is given to that identity. If the original used another PUID/PGID, the review names any media or download folder Thelxinoe's identity can't read or write. Adjust that folder's permissions yourself (for example, give Thelxinoe's group access), then review again. Thelxinoe never changes media ownership.

### 2. Connect it

1. Share a Docker network with the existing service. To reuse one, add `compose.override.yaml` beside Thelxinoe's `compose.yaml`:

   ```yaml
   networks:
     default:
       external: true
       name: media_network
   ```

   Use its actual name from `docker network ls`. Choose Thelxinoe's storage/network layout before first initialization.

2. For playback, mount the same media into Thelxinoe. Service paths can differ. For example, Radarr's `/tank/media/movies:/movies` and Thelxinoe's `/tank/media:/media` identify the same movies. You can add separate folders such as `/tank/shows:/media/tv` beneath `/media`. Installing new media services requires the single shared `/media` mount without child mounts.
3. Open **Settings → Media services**, select the service and use **Connect existing …** with its container, internal port, URL Base and API key (for NZBGet, its username and password). For Recyclarr, choose its container under **Connect an existing job container**; Thelxinoe validates its configuration read-only. **Test connection** repeats the read-only check; **Forget connection** removes only Thelxinoe's record.

A Connected service's container may be recreated by Compose or an updater. Thelxinoe follows the new container when it keeps the same container name, mounts, API identity and credentials. Otherwise choose its new container in **Edit connection**.

### 3. Take ownership

**Take ownership** opens a guided ownership transfer. You can close it at any time; the work continues and the service shows **Open ownership transfer**.

1. **Review changes**: the original and replacement images, storage, identity, published ports (rebound to this host's loopback address), aliases and every application setting the copy changes, such as URL Base and authentication. Service links with Owned services are created after completion; an existing matching record is offered for **Import existing** instead of being overwritten. Dependencies Thelxinoe doesn't own stay external.
2. **Confirm automation is retired**: Thelxinoe shows the updaters and containers with Docker access it can see. Declare that cron jobs, systemd timers, CI/CD, configuration management and manual Compose commands won't touch the original. For a Compose project, choose **Detach only this service** (remove it from the project's files and never run `down`, `rm` or `--remove-orphans`) or **Retire the whole project's automation**.
3. **Confirm the transfer**. Thelxinoe disables the original's restart policy and stops it, copies its configuration to a verified transfer snapshot and validates a disposable copy with synthetic media and no network route. It then starts the replacement, commits ownership under an operational hold, runs only the setup you reviewed and completes when every required check passes. Normal operations resume only then.

The original container and its configuration folder are kept, stopped with restart disabled. After completion, **Remove the stopped original container** deletes only that container, never its configuration.

If a step fails before the replacement starts, Thelxinoe restores the original automatically. After the replacement has started, normal operations stay held and **Open transfer recovery** shows what changed since activation, what recovery can't undo and the available choices: repair and continue, return to the original, restore the transfer snapshot, or suspend for manual resolution. A replacement never starts while the original can run. Returning to the original removes the stopped replacement container and keeps its configuration, so you can take ownership again later. Restoring the transfer snapshot builds a new replacement and runs the reviewed setup again for it. A recovery you approve finishes even if the page closes or Thelxinoe restarts. Service updates, backups and lifecycle actions wait while a service is held.

Read-only supplementary mounts, such as a certificate folder or a single custom script, are copied into managed storage and mounted read-only at the same paths.

## Development

Development requires Rust 1.96+, Node 24+ and pnpm 12.18.0, Perl, FFmpeg/FFprobe 7.1+ and Docker with Linux containers.

```sh
pnpm install --frozen-lockfile
pnpm run dev
```

Open http://127.0.0.1:5173 and create the first administrator. The server runs on port 8484; development state stays in `.local`. Ctrl+C stops both processes.

| Command                | Purpose                                                                                                                        |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| `pnpm run dev:web`     | Web app only                                                                                                                   |
| `pnpm run dev:mock`    | Mock preview with switchable admin and user views and disposable sample data on a free port; no server or Docker required      |
| `pnpm run dev:desktop` | Desktop app; requires a running server                                                                                         |
| `pnpm run dev:fresh`   | Windows: fresh profile at http://127.0.0.1:18486; previous runs remain in `.local/dev-runs`                                    |
| `pnpm run dev:online`  | Windows: reuse the saved online profile at https://localhost:22443, with LAN access and UDP discovery; containers keep running |
| `pnpm run validate`    | Formatting, lint, Rust/web checks, unit tests and web build                                                                    |
| `pnpm run ci`          | Every [CI phase](scripts/ci.mjs) for this platform, or only the phases given, including Docker fixtures and desktop app checks |

New `dev:online` profiles use separate controller storage, even when a data folder is reused after a reset. Keep `server/controller-storage-id` with the saved database and key so later launches reconnect to the same controller state.

For the mock preview, run `pnpm run dev:mock` after installing dependencies and open the URL printed at startup. Set `THELXINOE_MOCK_PORT` to choose a fixed port. Restart after source edits. FFmpeg enables the local sample player. Changes last until restart; `POST /__mock/reset` on the preview restores the sample data. Movie and show details are available at `/movie/11` and `/tv/22`. The Admin and User switch next to Service scenarios at the bottom right reloads the preview as the administrator or as the regular user Alex; resetting restores the admin view. Run `pnpm run test:ui:mock` for the browser checks and screenshots in `playwright-report/mock` and `test-results/mock`.

`dev:online` also listens at `http://<LAN-IP>:18888` and `https://<LAN-IP>:22443`. It selects an active LAN interface; set `THELXINOE_ONLINE_LAN_IP` or run `pnpm run dev:online -LanAddress 192.168.1.10` to choose another address assigned to this PC. Other PCs and Jellyfin clients can discover the server on UDP 7359. Allow TCP 18888/22443 and UDP 7359 from the local subnet through Windows Firewall. Connect online accounts from https://localhost:22443 on the server PC.

Open each provider page for connection instructions and application setup. Administrators configure credentials once; each user connects YouTube/Twitch or tracks Kick channels. Local metadata comes from your Radarr/Sonarr/Lidarr managers; files remain usable without them.

## Source map

Code and tests define behavior. Keep docs to commands, operational prerequisites and limits; put setup help beside the controls it explains.

| Area                           | Entry points                                                                                                                                             |
| ------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Server/API/configuration       | [router](apps/server/src/lib.rs), [configuration](apps/server/src/config.rs), [.env.example](.env.example)                                               |
| Database                       | [schema](crates/database/schema.sql), [runtime](crates/database/src/lib.rs), [server SQL](apps/server/src/storage)                                       |
| Identity and permissions       | [authentication](crates/auth/src), [security](apps/server/src/security.rs), [capabilities](crates/core/src)                                              |
| Catalog and playback           | [catalog](crates/catalog/src), [playback](crates/playback/src), [server playback](apps/server/src/playback.rs)                                           |
| Providers                      | [server](apps/server/src/online), [pages](frontend/src/lib/providers), [setup instructions](frontend/src/lib/providers/ProviderSetupInstructions.svelte) |
| Jellyfin clients               | [adapter](apps/server/src/jellyfin), [protocol checks](scripts/test-jellyfin.mjs)                                                                        |
| Media services and auto-delete | [media services](apps/server/src/managers), [controller](apps/docker-controller/src), [auto-delete](apps/server/src/managers/retention.rs)               |
| Web and desktop apps           | [web app](frontend/src/App.svelte), [shared controls](frontend/src/lib/ui), [desktop app](apps/desktop/src)                                              |
| Builds and releases            | [commands](package.json), [CI](.github/workflows/ci.yml), [Dockerfile](Dockerfile), [release protocol](crates/releases/src/lib.rs)                       |

## Limits

Supported targets: Linux x86-64 server, Windows x64 and Fedora 45 x86-64 desktop app and Chromium web app/PWA. Hardware transcoding supports Intel GPUs only. Provider playback is public media only; connecting an online account does not grant restricted playback. Offline media, casting, background Web Push, remote API-only managers and full Jellyfin server compatibility are outside scope.

Wholphin 1.0.8 and Jellyfin Android TV 0.19.10 were locally checked for local media; online libraries were checked in Wholphin only. Wholphin can lose a long active subtitle cue after seeking. Universal audio transcoding without playback-info is unsupported. LAN broadcast discovery still needs testing on a real LAN. Repeat client checks before claiming support for newer versions.

Released database schemas upgrade in place. See [deployment, backups and release commands](docs/OPERATIONS.md) and [test commands](docs/TESTING.md); current CI results are in [GitHub Actions](https://github.com/Valtrius/thelxinoe/actions/workflows/ci.yml).

## Report a problem

Open an [issue](https://github.com/Valtrius/thelxinoe/issues) with the server version (**Settings → Server**), what you did and what happened. Attach **Settings → Server → Diagnostics → Export redacted diagnostics** and recent logs from `docker compose logs --since 1h server controller`; check the logs for anything private first. For the desktop app, include its version from **Settings → Desktop**.
