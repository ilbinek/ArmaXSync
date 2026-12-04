# Changelog

All notable changes to ArmaXSync. The section for a version becomes its GitHub
release notes, which the desktop app and the server show before updating.
Run `task release:bump -- X.Y.Z` to turn "Unreleased" into a version.

## [Unreleased]

## [0.4.1] - 2026-12-04

### Changed
- Releases: the Docker image now packages the server binaries attached to the release instead of compiling them again, so it is published within minutes of the other downloads. Its contents are unchanged.

## [0.4.0] - 2026-12-04

### Added
- Server: pick the folders a mirror copies from a tree of the source repository, instead of typing folder names. **Choose folders…** is on the repository's *Automation* tab and in the *New repository* dialog, so the first pull already uses the selection.
  - **Mirror new addons automatically**: when on, addons added to the source later are mirrored too. When off, only the ticked folders are, and new addons are marked *new* until you tick them.
  - Subfolders can be unticked too, for example an addon's optional files.
  - Saving shows which published folders the next pull will remove.
- Server: mirrors of password-protected repositories can be created with their login and password in the *New repository* dialog.

### Changed
- Server: a mirror now publishes exactly the selected content. Folders you untick, and folders deleted from the source, are removed on the next pull. Before, they stayed published as stale copies. A mirror limited with the old "Only these folders" list drops such leftovers the next time it pulls.

## [0.3.2] - 2026-12-04

### Added
- Server admin: **Check now** next to the server version on the Dashboard checks for a new release right away. Before, the server only checked every few hours, and the only manual check was in the command palette.

### Fixed
- Server admin: opening **What's new** on the update banner no longer breaks the page layout (the dialog was drawn inside the page and pushed the Dashboard down).

## [0.3.1] - 2026-12-04

### Added
- Choose what to download from a repository. The new **Content** tab lists every folder of the repository with its size. Untick any addon or subfolder, and syncs no longer download, update or delete it.
  - **Download new mods automatically** (on by default). When off, addons added to the repository later stay excluded and are marked *new*.
  - When you exclude folders that are already downloaded, the app offers to delete them to free space.
  - The repository modset no longer selects excluded addons, so *Play* does not report them as missing. Events warn when one of their required addons is excluded.
  - A repository whose excluded content changed while the rest did not stays *Up to date*.
  - CLI: `repo content`, `repo skip`, `repo unskip`, `repo purge` and `repo set --include-new`.

### Fixed
- Event syncs no longer delete other addons that sit next to the event's addons in the same parent folder (for example `group/@cba` when the event uses `group/@ace`).
- Server deb/rpm: upgrading no longer hands `/var/lib/armaxsync` to the `armaxsync` user when the service runs as another user (`User=` in a drop-in), which stopped the server from starting.

## [0.3.0] - 2026-12-03

### Added
- Server: repositories can be stored in a folder of your choice.
  - `repos_dir` in `config.toml` (or `ARMAXSYNC_REPOS_DIR`) sets the default parent folder.
  - Upload/push and mirror repositories can have a storage folder of their own, chosen when you create them. Files already in that folder become the first revision, so a mirror created on top of an old copy only downloads what differs.
- Server: **Move storage** moves a repository to another folder, or back to the default one, while players keep downloading.

## [0.2.1] - 2026-11-20

### Fixed
- The desktop installers and the desktop update manifest are attached to the release (0.2.0 shipped without them). The release workflow now refuses to publish a release that is missing them.

## [0.2.0] - 2026-11-20

### Added
- Automatic updates: the desktop app installs signed updates from GitHub releases; the server checks for new releases, shows them in the admin UI and can update itself with one click when run under systemd.
- Signed release artifacts, `SHA256SUMS`, and `server-latest.json` / `latest.json` update manifests.
- Redesigned desktop app and web admin: a dark "tactical" theme (light theme available), icons, and clear loading, empty and error states.
- Desktop: first-run setup, a launch readiness checklist with "Sync & launch", a downloads panel, sync previews grouped by addon, drag-and-drop load order, a live RPT log with error highlighting, and build/push progress.
- Admin: a dashboard, staged file changes shown in the file tree with per-item undo, an upload queue, publish review with conflict detection, a job log drawer, and readable audit log and statistics.
- Public repository pages share the admin look, with join instructions and a download link.
- In-depth statistics in the admin UI, also available per repository:
  - traffic by type and by repository (hourly or daily)
  - unique players: daily, weekly, monthly, and new vs returning
  - client programs and ArmaXSync versions
  - top addons
  - peak-hours heatmap
  - download speed, aborted transfers and errors
  - repository size and publish history, job success rates and durations
  - a live view of current activity
  - CSV export
- Players are counted privately: a monthly-salted IP hash folded into HyperLogLog sketches. IP addresses are never stored. Configured under `[stats]`, with retention settings.
- `trusted_proxies` accepts CIDR ranges.
- Topographic map backdrop, page transitions and a command palette (Ctrl+K) in the admin UI; live speed sparklines in the desktop app.

### Fixed
- Saving repository settings no longer overwrites events or mirror settings changed elsewhere.
- One unreachable repository no longer stops the desktop app from checking the others.
- Sign-out is available on phones; uppercase repository names open correctly after creation.

### Changed
- Release assets are named per target (`armaxsync-server-x86_64-unknown-linux-musl`, …).
- Docker images are published as `ghcr.io/ilbinek/armaxsync-server` with `X.Y.Z`, `X.Y` and `latest` tags.

## [0.1.0]

- First release: CLI, desktop client and repository server, wire-compatible with ArmA3Sync.
