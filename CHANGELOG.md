# Changelog

All notable changes to RustyLox will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.6.1] - 2026-12-26

### Security
- Updated dependencies with known advisories, including `zip` 2 to 9 (backup restore and plugin installation)

## [1.6.0] - 2026-12-26

### Changed
- MQTT to Miniserver over HTTP: values now go through an outbox that keeps only the latest value per virtual input and sends at most 2 requests per second. An unchanged value is sent again only if the last successful send is at least 10 minutes old; "Disable cache" on a topic turns this off. If a value changes several times while it waits, only the last one is sent over HTTP, so short pulses can be lost there. UDP still sends every message, now before HTTP and without waiting for it
- A virtual input that the Miniserver does not know (404) and that never accepted a value is skipped for 10 minutes. Reloading the subscriptions clears this memory
- If the Miniserver cannot be reached or answers 401, 403 or 503, the relay waits 10 seconds, keeps the values and sends every value again on its next arrival
- "Rejected by Miniserver" in the MQTT statistics no longer counts throttled or unreachable requests

### Fixed
- The relay honours `429 Too Many Requests` from the Miniserver (firmware 17.3): it waits for `Retry-After` and then sends the newest value. So far a 429 was shown as 404 and the value was lost
- The Incoming Overview shows the real status code of the last request
- A changed Miniserver configuration reaches the relay without a restart
- The health check no longer sends a request to the Miniserver whose result was ignored

## [1.5.0] - 2026-11-07

### Added
- Weather: with `SendMqtt` on, every refresh publishes the next 48 hours as one retained JSON message on `<MqttTopic>/forecast/hourly` (default `weather/forecast/hourly`): `fetched_at`, `location` and `hours[]` with `t` (UTC), `temp_c`, `rad_w_m2`, `cloud_pct`, `precip_mm`. Until now the switch only logged that it would publish. Local Open-Meteo hours are converted to UTC through the named zone, so hours after a clock change are not shifted. The forecast also requests `cloud_cover`.

## [1.4.4] - 2026-10-04

### Security
- UI and plugin pages now send `X-Frame-Options: SAMEORIGIN`, `X-Content-Type-Options: nosniff`, `Referrer-Policy`, `Permissions-Policy` and `Content-Security-Policy: frame-ancestors 'self'`; so far only API responses carried security headers. RustyLox pages can no longer be framed by another site. A header a plugin script sets itself is kept. The content restrictions of the API's Content-Security-Policy are not applied to the UI, because the addon page frames the addon's own dashboard and plugin pages are third-party code

### Changed
- Plugin PHP and Perl scripts are killed after 60 seconds and the request is answered with `504 Gateway Timeout`; before, a hanging script kept its process and the request open without limit. A plugin page that legitimately works longer than 60 seconds within one request is now cut off

## [1.4.3] - 2026-10-04

### Security
- Cleared the remaining dependency advisories; the security audit in CI is green again. The unused `quick-xml` dependency is removed, and `rumqttc` is built without its default TLS stack, which pulled in `rustls` 0.22 and `rustls-webpki` 0.102. The MQTT gateway connects to the broker over plain TCP as before; MQTT over TLS was not available before and is not available now

## [1.4.2] - 2026-10-04

### Security
- Updated dependencies with security advisories: `rustls` 0.23.45, `rustls-webpki` 0.103.15, `lettre` 0.11.23, `quinn-proto` 0.11.19, `crossbeam-epoch` 0.9.21, `anyhow` 1.0.104. Still open: `quick-xml` 0.36 and the `rustls-webpki` 0.102 pulled in by `rumqttc` 0.24

### Changed
- GitHub Release notes are now taken from the `CHANGELOG.md` section of the released version instead of a hard-coded text

## [1.4.1] - 2026-10-03

First published image of the 1.4 line: the `v1.4.0` tag exists, but its Docker image never built. See 1.4.0 below for the functional changes.

### Fixed
- Docker image build: Debian 11 security packages are now fetched from `archive.debian.org`, since they were removed from `deb.debian.org` after Debian 11 reached end of life. The image stays on Debian 11 for PHP 7.4 plugin compatibility; note that Debian 11 no longer receives security updates

## [1.4.0] - 2026-10-03

### Security
- **Breaking for unauthenticated callers:** every `/api/*` route now requires authentication (session cookie, JWT or API key). Still public: `/health`, `/api/health`, `/api/auth/login`, `/api/addons/register`, `/forecast` and the Miniserver virtual-input path `/dev/sps/io/*`. Scripts or plugins that called the API without credentials now get `401`
- The post-login redirect no longer accepts protocol-relative targets (`//host`, `/\host`), closing an open redirect
- The log viewer HTML-escapes file names, paths and the search term
- Unknown addon names are HTML-escaped on the addon pages
- Addon registration validates the addon name (1-64 characters of letters, digits, `-`, `_`, `.`) and requires an `http`/`https` URL with a host
- The local IP is validated before it is written into the dnsmasq configuration

### Fixed
- The log viewer no longer panics when highlighting a search term in lines containing multi-byte characters
- The MQTT statistics page and API answer `503` instead of panicking when the MQTT gateway is not running
- When an addon rejects a configuration, its reason is shown (API `400` with the reason, UI "Not saved: ...") instead of "addon offline"

## [1.3.3] - 2026-07-19

### Changed
- Installed addon cards on `/addons` now link to a new `/addons/:name/ui` route that embeds the addon's own web UI in an iframe inside RustyLox's navbar/footer chrome, instead of linking straight out to the addon's raw URL. Button renamed "Open Dashboard" -> "Addon UI"

## [1.3.2] - 2026-07-19

### Fixed
- Addon dashboard link now opens in the same tab, matching the existing Settings link, instead of a new browser tab/window

## [1.3.1] - 2026-07-18

### Added
- Dashboard now shows an Addons card (installed count + link to `/addons`), matching the existing Plugins card
- Installed addon cards on `/addons` now have an "Open Dashboard" link to the addon's own self-registered `config_api_base_url`, alongside the existing Settings link

## [1.3.0] - 2026-07-17

### Added
- Containerized addons: external addon processes (piloted by `kia-connect-bridge`) can self-register with RustyLox over HTTP, are discovered via a GHCR-backed catalog (`GET /api/addons/catalog`, filtered by the `io.rustylox.addon` OCI label), and get a generic settings page (`/addons/:name/settings`) rendered from each addon's own JSON schema/config
- New `addon-registry` crate: `Registry` (JSON-persisted, atomic tmp+rename), `proxy` (schema/config/save proxying to a registered addon's `config_api_base_url`), `CatalogClient` (GHCR discovery, 10-minute cache)
- Addons page in the web UI (Installed / Catalog tabs)

### Security
- The addon proxy client no longer follows HTTP redirects — closes an SSRF/confused-deputy path where a malicious or compromised addon could use a redirect response to pivot a proxied request to an internal host

## [1.2.2] - 2026-06-10

### Fixed
- Public plugin pages (`webfrontend/html`) are now actually served without authentication, matching LoxBerry: the Loxone Miniserver can poll plugin endpoints (VirtualIn/Out) without cookies or API keys. Admin routes under `/plugins` (list, install, details, uninstall) remain protected
- `QUERY_STRING` is now forwarded on the public plugin routes, so `$_GET` / `CGI->param()` work in public PHP/CGI scripts (previously only the authenticated routes received it)
- `GET /plugins/<name>/` now serves the plugin index document (index.php → index.cgi → index.html fallback); previously it returned 404
- Public plugin routes now accept POST requests, and Perl CGI scripts now receive the POST body on stdin (previously only PHP did)

### Added
- Unit tests for `REQUEST_URI` construction and path traversal protection; router-level tests pinning the public/protected boundary of the `/plugins` URL space

### Changed
- `graphify-out/cache/` and `graphify-out/cost.json` (~40 MB of derived analysis data) are no longer tracked in git

## [1.2.1] - 2026-05-08

### Fixed
- Plugin public files now served at the LoxBerry-compatible URL `/plugins/<name>/<path>` (was `/plugins/web/<name>/<path>`); CSS, JS and images referenced by plugins such as Sonos now load correctly
- `REQUEST_URI` and `QUERY_STRING` are now forwarded to the index handler so plugin forms see the correct query parameters
- `REQUEST_URI` CGI environment variable set in both PHP and Perl execution contexts so plugins that use `$ENV{REQUEST_URI}` for form actions or SELFURL templates get the right value

## [1.2.0] - 2026-05-08

### Fixed
- Plugin dependency installation now uses `sudo apt-get`/`sudo dpkg`, errors during install are logged, and a sudoers entry covers group users

## [1.1.9] - 2026-05-08

### Fixed
- Docker image: `/opt/loxberry` is group-owned by gid 100 with `g+w`, so `--user` overrides keep write access

## [1.1.8] - 2026-05-08

### Fixed
- Plugin installation falls back to the system `/tmp` when `lbhomedir/tmp` is not writable

## [1.1.7] - 2026-05-08

### Fixed
- Logging defaults to global `info` level so `plugin_manager` and `web_ui` logs appear without an explicit `RUST_LOG`

## [1.1.6] - 2026-05-08

### Fixed
- MQTT broadcast channel buffer increased to 4096 and receiver lag downgraded from error to warning

## [1.1.5] - 2026-05-08

### Fixed
- `lbhomedir/tmp` is now created at daemon startup (alongside `log/system`), so it always exists regardless of Docker image age or volume mounts that wipe `/opt/loxberry/` contents — eliminates the root cause of `Permission denied` during plugin ZIP extraction

## [1.1.4] - 2026-05-08

### Fixed
- `sudo: you do not exist in the passwd database` no longer spams logs every 15 minutes: `docker-entrypoint.sh` now registers the current UID in `/etc/passwd` if missing (rootless Docker / `--user` override), and `weather.rs` tries `pkill` directly before falling back to `sudo`, with stderr suppressed on both attempts

## [1.1.3] - 2026-05-07

### Fixed
- Plugin installation no longer fails with `Permission denied` when `lbhomedir/tmp` is unwritable: both the upload handler and ZIP extraction now fall back to the system `/tmp` automatically
- All temp-dir error paths now log at `error!` level (uid/gid/mode/euid/egid) so the root cause is always visible in `docker compose logs`, regardless of `RUST_LOG` level

## [1.1.2] - 2026-05-07

### Added
- Diagnostic logging at both plugin temp-dir creation sites: logs lbhomedir/tmp path, parent directory uid/gid/mode, and process euid/egid to help diagnose `Permission denied (os error 13)` in restricted container runtimes

## [1.1.1] - 2026-05-07

### Fixed
- Plugin installation: pre-create `/opt/loxberry/tmp/` in the Docker image so the upload handler never needs to create it at runtime (fixes `Permission denied (os error 13)` on restricted container runtimes)
- Plugin ZIP extraction: use `TempDir::new_in(lbhomedir/tmp)` instead of the system `/tmp`, ensuring extraction works in environments where `/tmp` access is restricted

## [1.1.0] - 2026-05-06

### Added
- Plugin cron script auto-execution: scripts installed into `system/cron/<interval>/` are now executed on the corresponding schedule (1 min through monthly), matching LoxBerry behaviour
- Plugin daemon auto-start: all plugins with a daemon script are automatically started at system boot
- `Base.Country` config field — `lbcountry()` in the Perl/PHP SDK now returns the configured value

### Fixed
- Plugin web handler: all hardcoded `/opt/loxberry` paths replaced with the runtime `lbhomedir` value
- Plugin web handler: missing CGI environment variables added to PHP and Perl execution contexts (`LBPTEMPLATEDIR`, `LBPBINDIR`, `LBPCGIDIR`, `SERVER_NAME`, `REMOTE_ADDR`, `HTTP_COOKIE`, `PLUGINDATABASE`, `LBSVERSION`, `PERL5LIB`)
- Plugin hook environment: added `LBPCGIDIR`, `PLUGINDATABASE`, `LBSVERSION`, `LBVERSION`
- Plugin install: `run/plugins/<folder>/` and `run/system/` directories are now created at install time

## [1.0.2] - 2026-05-06

### Security
- Add authentication guards to all previously unprotected email, tasks, and system-update API endpoints (C-3)

### Fixed
- Version comparison in `check_update` now uses semver-aware tuple comparison — `v0.10.0` correctly evaluates as greater than `v0.9.0`

### Docs
- Update CLAUDE.md project status to v1.0.1 with full security model reference

## [1.0.1] - 2026-05-06

### Fixed
- System backup no longer includes `data/system/miniserver-backups/` — those archives are large and managed by their own backup subsystem

## [1.0.0] - 2026-05-06

### Security
- Require `JWT_SECRET` and `ADMIN_PASSWORD` environment variables — no insecure hardcoded defaults
- `JWT_SECRET` must be at least 32 bytes; `ADMIN_PASSWORD` must be at least 8 characters
- Per-IP login rate limiting: 10 attempts per 15-minute window with automatic reset on success
- Return generic `InvalidCredentials` for disabled/locked accounts to prevent account enumeration
- Auth guards added to all backup, config, metrics, and plugin API endpoints (previously unauthenticated)
- Prevent deletion of the last admin account
- Script path traversal check in task scheduler (`../` and absolute paths rejected)
- Explicit CORS policy replacing `CorsLayer::permissive()`

### Changed
- Atomic config writes: `general.json`, plugin database, and email history use write-to-`.tmp`-then-rename
- Backup creation and restore wrapped in `tokio::task::spawn_blocking` to avoid blocking the async runtime
- Plugin log writes wrapped in `spawn_blocking`; log rotation happens in the same blocking task
- Task execution timeout set to 300 seconds
- `RwLock`/`Mutex` poison recovery across mqtt-gateway, miniserver backup job map
- Stale miniserver backup job TTL: entries older than 600 seconds are pruned automatically
- Docker Compose files require `JWT_SECRET` and `ADMIN_PASSWORD` via `${VAR:?message}` syntax

### Added
- `.env.example` template with all required environment variables documented

## [0.8.25] - 2026-04-18

### Fixed
- MQTT gateway now re-subscribes to all topics after broker reconnect; a clean-session reconnect previously silently dropped all subscriptions
- Exponential backoff on MQTT broker connection failures (5 s → 10 → 20 → 40 → 60 s cap) to reduce log noise during prolonged outages
- Miniserver reboot detector: collapse nested `if let` into a match guard (clippy::collapsible_match)

### Changed
- Replace `sort_by` comparators with `sort_by_key` across logging, backup, and MQTT stats modules (Rust 1.95 `clippy::unnecessary_sort_by`)
- Set `reqwest` to `default-features = false` at the workspace level, removing unused native-TLS and OpenSSL transitive dependencies

## [0.8.11] - 2026-04-06

### Changed
- Weather config UI: add warning banner that the cloud emulator is Miniserver Gen 1 only

## [0.8.10] - 2026-04-06

### Fixed
- Add detailed tracing/debug logging to `loxone_forecast` handler to diagnose empty-reply issue on port 6066
- Upstream fix: correct hourly weather rows showing hour "00" for all entries (use NaiveDateTime instead of NaiveDate)
- Upstream fix: add `shortwave_radiation` and `dew_point` fields to weather data

## [0.8.9] - 2026-04-06

### Fixed
- loxone_forecast handler: replace Response::builder().unwrap() with safe into_response()
- Add /ping diagnostic route to emu router
- weather-not-enabled now correctly returns 204 No Content

## [0.8.8] - 2026-04-06

### Fixed
- Fix rustfmt formatting of import in main.rs (CI lint failure)

## [0.8.7] - 2026-04-06

### Fixed
- Port 6066 (Loxone Cloud Emulator) no longer requires authentication — the Miniserver connects without credentials
- Replaced full app router on port 6066 with a minimal `create_emu_router` serving only `/forecast/` without auth middleware

## [0.8.6] - 2026-04-06

### Fixed
- dnsmasq now binds all interfaces (`listen-address=0.0.0.0` + `bind-interfaces`) so Docker port mapping host:53→container:5353 works correctly
- Added TCP port mapping `53:5353/tcp` to docker-compose.yml for DNS over TCP

### Fixed
- dnsmasq config now includes `address=/weather-beta.loxone.com/<ip>` alongside `weather.loxone.com` so both Loxone weather endpoints are redirected correctly
- dnsmasq config is now written immediately when weather settings are saved via the UI (previously only written on next weather refresh cycle)

## [0.8.2] - 2026-03-29

### Changed
- CI pipeline now runs lint and tests on every push to `main` and on pull requests (not just tags)
- arm64 Docker builds use a native `ubuntu-24.04-arm` runner instead of QEMU emulation
- Docker build split into per-arch matrix jobs that push by digest, assembled by a manifest job
- Per-platform GHA cache scopes prevent cross-architecture cache pollution
- `lint` and `test` are now separate jobs; `cargo test --all` was previously missing
- Removed `--release` flag from clippy (incorrect for linting)
- Release job extracts the binary from the published Docker image instead of rebuilding from source
- All runners pinned to `ubuntu-24.04` instead of `ubuntu-latest`

## [0.8.0] - 2026-03-28

### Changed
- **MQTT nav simplified** — removed "Incoming Overview" and "MQTT Finder" as separate nav items; MQTT label now links directly to Configuration
- **Incoming Overview** and **MQTT Finder** moved into tabs on the MQTT Gateway Configuration page (`/mqtt/config`)
- Removed the old "Incoming Messages" (SSE live feed) tab from Configuration
- Both new tabs use lazy initialization — polling only starts when the tab is first activated

## [0.7.0] - 2026-03-25

Phase 7a complete — all web UI features for backend functionality delivered.

### Added
- **System Update UI** (`/system-update`) — check GitHub releases, view release notes and download assets, update instructions
- **Email send history** — file-persisted JSON history at `data/system/email_history.json` with sent/failed status badges
- **Task execution history** — file-persisted at `data/system/task_history.json` with duration and status display
- **CSS accessibility pass** — skip-to-content link, `:focus-visible` outlines, mobile hamburger nav, `.sr-only` utility, print styles, 480px breakpoint
- "Update" navigation link added to all templates
- Base64 encoding/decoding support
- Miniserver communication enhancements and simulator
- Integration tests for inbound Miniserver communication

### Fixed
- Task execution history no longer empty (stateless-per-request scheduler now uses file persistence)
- Vitoconnect plugin compatibility restored
- Removed `port_override` from miniserver simulator

### Changed
- Phase 7a marked complete — all web UI features for backend functionality delivered
- `PHASE7A_PLAN.md` renamed to `PHASE7A_COMPLETE.md`

## [0.6.22] - 2026-03-22

### Fixed
- MQTT monitor and Miniserver monitor no longer show a blank message list after the DOM refactor in v0.6.21
  - `wrapper.firstChild` was returning a whitespace text node (leading newline from the template literal) instead of the actual `<div>` element
  - Fixed by using `wrapper.firstElementChild` which correctly skips text nodes

## [0.6.21] - 2026-03-22

### Added
- Documentation for Vitoconnect plugin integration (`docs/vitoconnect-integration.md`)
  - Data flow from Viessmann API to Miniserver (MQTT and HTTP)
  - Sending commands from Miniserver to Viessmann via HTTP Virtual Outputs
  - Complete reference of all supported `setvalue` parameters
  - Plugin configuration, troubleshooting, and prerequisites

## [0.6.20] - 2026-03-22

### Added
- Authentication middleware now enforces login redirect for the entire web UI, not just individual routes
- Unauthenticated requests are redirected to `/login?redirect=<original_path>` so users return to their destination after login
- Session cookie (`lb_token`) is set on successful login and cleared on logout
- Public paths (`/login`, `/static/`, `/health`) bypass auth checks

## [0.6.19] - 2026-03-22

### Fixed
- Backup ZIP operations now correctly convert `ZipError` to `rustylox_core::Error`
- Fixed Docker build failure caused by missing `From<ZipError>` trait implementation

## [0.6.18] - 2026-03-22

### Changed
- **Breaking**: Renamed all `loxberry-*` crates to `rustylox-*` (`rustylox-core`, `rustylox-config`, `rustylox-logging`, `rustylox-daemon`, `rustylox-metrics`)
- **Breaking**: Prometheus metrics prefix changed from `loxberry_` to `rustylox_`
- Backup format switched from tar.gz to ZIP (Deflate compression)
- Dockerfile and CI binary name updated to `rustylox-daemon`

### Fixed
- Backup metadata now uses the actual build version instead of hardcoded "4.0.0.0"

## [0.6.17] - 2026-03-22

### Added
- Miniserver backup: real-time progress bar during backup download via Server-Sent Events (SSE)
- Backup Now button returns immediately; background task streams per-file progress to the browser
- Progress bar shows file count (done / total), current file path, and animated fill
- SSE endpoint: `GET /miniserver/backup/:id/progress/:job_id`
- JS `EventSource` handles `start`, `file`, `done`, and `backup_error` events

## [0.6.16] - 2026-03-22

### Changed
- Miniserver backup now performs a **full recursive backup** of all data directories: `log`, `prog`, `sys`, `stats`, `temp`, `update`, `web`, `user`
- Filesystem is walked via BFS using `/dev/fslist/<dir>/` — subdirectories are followed automatically
- `/sys/internal/` is skipped (causes errors on many Miniserver firmware versions)
- All files are packed into a single ZIP with directory structure preserved (`prog/Default.Loxone`, `log/2024-01-01.log`, etc.)

## [0.6.15] - 2026-03-22

### Fixed
- CI: clippy errors in `miniserver_backup.rs` — `&PathBuf` → `&Path` (ptr_arg), `std::io::Error::other()` (io_other_error)
- CI: security audit — updated `rustls-webpki` 0.103.9 → 0.103.10 (patches RUSTSEC-2026-0049); 0.102.x series (via rumqttc) acknowledged in `audit.toml`

## [0.6.14] - 2026-03-22

### Changed
- Miniserver backup now downloads **all files** from the `/prog/` directory (`.Loxone` project files, `permissions.bin`, and any other binaries) and packages them into a single `.zip` archive instead of saving only the first `.loxone` file
- Backup filenames now use `.zip` extension (`Backup_<name>_<timestamp>.zip`)
- Log messages report the number of files packed and the total archive size

## [0.6.13] - 2026-03-22

### Added
- Miniserver backup: full backup feature downloading `.loxone` project files via Miniserver filesystem API (`/dev/fslist/prog/`, `/dev/fsget/prog/`)
- Miniserver backup: automatic scheduling per Miniserver (configurable interval: 6h / 12h / 24h / 48h / weekly) with background scheduler
- Miniserver backup: dedicated log file at `log/system/miniserver-backup.log` visible in the log viewer
- Miniserver backup: MS Backup page moved from System menu to Miniserver menu

### Fixed
- Miniserver backup: case-insensitive `.Loxone` extension matching (Miniserver stores files as `.Loxone` not `.loxone`)
- Miniserver backup: fallback search across multiple filesystem paths (`/prog/`, root, `/sd/`) with diagnostic output on failure
- Miniserver backup: correct `Content-Type: application/octet-stream` for file downloads
- CI: consolidated two redundant workflows into one; Docker image now built and pushed only once per tag

## [0.6.12] - 2026-03-22

### Added
- LoxBerry-compatible `/admin/system/tools/logfile.cgi` route for plugin log viewing
- Plugins calling `?logfile=/plugins/Foo/bar.log&header=html&format=template` now render via the built-in log viewer with path traversal protection

## [0.6.11] - 2026-03-22

### Added
- Log LAN IP address at startup so network address is discoverable
- Bind web server port from config (default 80)

### Fixed
- PHP 8 compatibility and plugin web CWD for Vitoconnect
- Web UI fetch error handling and API response mismatches
- Port reverted to 8080 after incorrect config-based change

### Performance
- CI: remove redundant `cargo build` step after `cargo clippy` (clippy already compiles)
- Dockerfile: switch to prebuilt `lukemathwalker/cargo-chef` image (~2-3 min saved per build)

### Chore
- Multiple clippy warning fixes across crates (useless_format, redundant_closure,
  io_other_error, dead_code, unused_imports, ptr_arg, for_kv_map, if_same_then_else,
  manual_range_contains, unused_variables)
- Re-enabled arm64 Docker image builds

## [Phase 6-7 milestone] - 2026-03-17

> Originally numbered 1.3.0 under the pre-release phase numbering scheme,
> which does not correspond to the git release tags used since v1.0.0.

### Added - Phase 6: Performance & Monitoring
- Database abstraction layer with PostgreSQL and SQLite support
- Email notification system with SMTP and HTML templates
- Task scheduler with cron expression support
- Network diagnostics tools (ping, port scan, connectivity tests)
- System health monitoring (CPU, memory, disk usage)
- Backup and restore functionality
- Enhanced health check endpoint with detailed metrics

### Added - Phase 7: Security Hardening
- JWT authentication with HS256 signing
- Role-Based Access Control (RBAC) with Admin, Operator, Viewer, PluginManager roles
- API key management with `lbx_` prefix and SHA-256 hashing
- Argon2id password hashing for secure credential storage
- Account lockout after 5 failed login attempts
- Security headers middleware (CSP, X-Frame-Options, etc.)
- Comprehensive audit logging for all security-sensitive operations
- Auth REST API endpoints (`/api/auth/*`, `/api/users/*`)
- In-memory session management with automatic expiry
- Default admin user creation on first run

### Fixed
- Disabled rate limiting to resolve Docker API failures
- Fixed "Unable To Extract Key!" errors on all endpoints

### Security
- All passwords now hashed with Argon2id
- JWT tokens for stateless authentication
- API keys stored as SHA-256 hashes
- Security headers on all HTTP responses
- Audit log for compliance and security monitoring

## [Phase 5 milestone] - 2026-03-16

> Originally numbered 1.2.0 under the pre-release phase numbering scheme;
> renamed to avoid clashing with the real v1.2.0 release (2026-05-08).

### Added - Phase 5: Logging & SDK
- Structured logging framework
- Plugin logging integration
- Configuration validation
- Initial backup/restore functionality

### Changed
- Brand new icon and logo design for RustyLox
- Comprehensive badges in README.md (license, language, CI status, etc.)
- MQTT configuration interface with subscriptions and conversions management
- RegEx filter support for MQTT subscriptions
- Real-time incoming messages viewer in MQTT config
- JSON expansion with boolean conversion display
- Updated all template files to include favicon and logo
- Enhanced README with better structure and badges
- Updated all phase documentation with status badges

### Added
- LICENSE file (Apache 2.0)
- CONTRIBUTING.md with contribution guidelines
- This CHANGELOG.md file

## [1.0.0] - 2026-03-15

### Added
- Complete Rust rewrite of LoxBerry
- Docker containerization with multi-stage builds
- Miniserver HTTP/HTTPS/UDP client
- MQTT Gateway with transformers
- Plugin management system
- Web UI with Askama templates + HTMX
- REST API with Axum
- Server-Sent Events for real-time MQTT monitoring
- Plugin lifecycle hooks
- Configuration management (JSON)
- Delta-sending optimization for Miniserver
- Reboot detection
- CloudDNS support

### Phase Breakdown

#### Phase 1 - Foundation
- Core types and error handling
- Configuration management
- Miniserver client
- REST API foundation
- Docker setup

#### Phase 2 - Plugin System
- Plugin database
- ZIP extraction
- Lifecycle hooks
- Plugin API endpoints
- SDK compatibility prep

#### Phase 3 - MQTT Gateway
- MQTT broker integration
- UDP listener
- Message transformers
- Bidirectional relay
- Hot-reload capability

#### Phase 4 - Web UI
- Dashboard
- Miniserver management
- MQTT monitor
- Plugin management
- Settings page
- Authentication support

## [0.1.0] - 2026-01-15

### Added
- Initial project scaffolding
- Cargo workspace setup
- Basic crate structure

---

## Release Notes

### Version 1.0.0 Highlights

This is the first stable release of RustyLox, a complete rewrite of LoxBerry in Rust. Key features:

**Performance**
- Native compiled code (vs interpreted Perl/PHP)
- Async I/O with Tokio runtime
- Thread-safe concurrent operations
- ~150MB Docker image

**Modern Stack**
- Rust 1.80+ (Edition 2021)
- Axum 0.7 web framework
- Askama templates + HTMX
- rumqttc MQTT client
- Docker containerization

**Compatibility**
- Compatible with LoxBerry configuration format
- MQTT protocol compatibility
- Plugin system (via SDK layer)
- Miniserver communication protocol

**Security**
- Type-safe Rust code
- Memory safety guarantees
- Secure credential storage
- HTTPS support

---

[Unreleased]: https://github.com/boernmaster/RustyLox/compare/v0.8.9...HEAD
[0.8.9]: https://github.com/boernmaster/RustyLox/compare/v0.8.8...v0.8.9
[0.8.8]: https://github.com/boernmaster/RustyLox/compare/v0.8.7...v0.8.8
[0.8.7]: https://github.com/boernmaster/RustyLox/compare/v0.8.6...v0.8.7
[0.8.6]: https://github.com/boernmaster/RustyLox/compare/v0.8.5...v0.8.6
[0.8.5]: https://github.com/boernmaster/RustyLox/compare/v0.8.4...v0.8.5
[0.7.0]: https://github.com/boernmaster/RustyLox/releases/tag/v0.7.0
[0.6.22]: https://github.com/boernmaster/RustyLox/releases/tag/v0.6.22
[1.3.0]: https://github.com/boernmaster/RustyLox/releases/tag/v1.3.0
[1.2.0]: https://github.com/boernmaster/RustyLox/releases/tag/v1.2.0
[1.0.0]: https://github.com/boernmaster/RustyLox/releases/tag/v1.0.0
[0.1.0]: https://github.com/boernmaster/RustyLox/releases/tag/v0.1.0
