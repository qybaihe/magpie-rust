# Changelog

All notable changes to Kestrel are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Dates use UTC.

## [Unreleased]

### Changed

- Desktop dashboard redesigned in a white / cool-black theme and wired to the PR #10 `/api/status` fields: agent routes (Claude Code, Codex, OpenCode, Gemini CLI), provider pool with 429/503 counts, failover groups, profiles, usage ledger and phone breaker state.
- Website rebuilt as a white / cool-black page with a manual theme toggle and an interactive stage: a macOS window (agent → `provider/model`, group 429 failover, profile switch, quota bars) next to an iPhone with the PAUSE button and four scene buttons.
- New light/dark showcase SVGs, demo GIFs, desktop and site screenshots; all 8 READMEs now use `magpie-rust` commands (`provider add`, `group add`, `claude <target>`, `save`/`use`, `quota`).

### Fixed

- Dispatch `POST /v1/messages`, `/v1/chat/completions` and `/v1/responses` with query strings (such as Claude Code's `?beta=true`) through provider pools, failover groups and agent routes instead of falling through to the default upstream. Same-protocol pool candidates preserve the original query string; cross-protocol bridge candidates drop client-protocol query flags.

## [0.6.0] - 2026-12-22

### Added

- Bidirectional **Messages ↔ Chat** cross-protocol bridges (`/bridge/v1/messages` and `/bridge/v1/chat/completions`) and a stateless **OpenAI Responses API → Anthropic Messages** bridge (`/bridge/v1/responses`) for common text and multi-tool workflows (JSON and SSE).
- Pass-through `/v1/responses` SSE lifecycle and disconnect validation (`response.created` through terminal `response.completed`/`incomplete`/`failed`/`cancelled`, open/close item pairing, `function_call` JSON arguments, premature EOF detection).
- Independent upstream credentials (`--anthropic-api-key` / `KESTREL_ANTHROPIC_API_KEY`, `--openai-api-key` / `KESTREL_OPENAI_API_KEY`) with strict cross-provider credential isolation and idempotency-gated safe 503 failover across Chat ↔ Messages and stateless Responses → Messages.
- Offline local Android release signing workflow (`mobile/android/build-release.sh`) with certificate pinning (`mobile/android/release-cert.sha256`), shipping a release-signed Android Companion APK (`kestrel-android-v0.6.0-vc9-release.apk` + `.sha256`).

### Changed

- Reject unsupported and stateful `/bridge/v1/responses` operations (`previous_response_id`, `conversation`, `store: true`, `background: true`, `item_reference`, sub-resource paths, server-side tools, `reasoning`, `strict: true` schemas, structured `text.format`/`verbosity`, media blocks) explicitly with HTTP 400 and `x-should-retry: false` rather than dropping fields silently.
- Route `/v1/responses/*` to `--openai-upstream` for same-protocol pass-through without cross-protocol fallback.
- Align all eight README translations and the GitHub Pages site to `v0.6.0`, the official `https://wnzai.github.io/kestrel/` website entry, and dynamic GitHub Stars badge.

## [0.5.1] - 2026-12-22

- Refresh download links, packaging labels, localized onboarding and social cards. No change to gateway behavior.

## [0.5.0] - 2026-12-22

- [v0.5.0](docs/releases/v0.5.0.md) adds an opt-in Messages to Chat adapter, desktop tray and paired LAN dashboard with optional controls. Dispatched writes now require shared idempotency for failover.

## [0.4.1] - 2026-12-22

### Fixed

- On Windows, keep the launcher's inherited standard pipes out of the
  background gateway so captured commands can reach EOF immediately.
- Bound startup retries by elapsed time. Test captured and inherited streams,
  PID cleanup and immediate restart with per-command deadlines.
- Run the Rust suite on Windows Server 2022 on pushes and pull requests.

## [0.4.0] - 2026-12-22

### Added

- Start a detached gateway with `kestrel up`, inspect it with `kestrel status --json`
  and drain it with `kestrel down`. A managed child watches its own PID file.
- Keep an existing custom Codex provider active. `kestrel connect codex` adds
  an opt-in profile and reports `codex --profile kestrel`.
- New desktop icons, light and dark artwork, and a headless desktop walkthrough
  across the website and eight README translations.

### Changed

- Size-optimized release builds with thin LTO and stripped symbols.
  See [measurements and limitations](docs/releases/v0.4.0.md).

## [0.3.0] - 2026-12-22

### Added

- Optional Anthropic and OpenAI routes plus ordered, explicit fallback URLs.
  Each request starts at its selected primary. Connection failures, pre-header
  timeouts, HTTP 429/502/503/504 and explicit 402/422 quota exhaustion can
  advance the route. Empty successes and started streams never trigger replay.
- Per-target TCP checks, last response target and recent failover events in
  the local status API, structured logs and the eight-language desktop UI.
- Reversible endpoint setup for Claude Code, Codex and OpenCode through
  `connect`, `disconnect` and `doctor`. Existing model lists and reasoning
  settings stay under client control. Desktop uses the same CLI sidecar.
- Two live Responses API checks with `codex/gpt-6.2-sol` returned HTTP 200
  and OK. Direct forwarding took 1.71 s and one timeout-driven switch took
  8.91 s. Each response reported 5,507 input and 5 output tokens, matching
  the task ledger. Local over-budget checks returned HTTP 400 in under 3 ms.
  These are individual observations including upstream time.

### Fixed

- Honor an explicit HOME before Windows APPDATA in both CLI and Desktop.
  The previous Windows release test inherited a roaming profile and looked
  for generated snippets in a different directory. The v0.2.0 tag exists,
  but its release workflow did not publish installers.
- Keep the setup and settings forms stable while the dashboard refreshes.

## [0.2.0] - 2026-12-22 (tag only)

### Added

- Kestrel Desktop for macOS arm64, Windows x64 and Linux x64. The Tauri 2 app
  bundles the CLI, guides first-time setup, starts and stops the gateway,
  provides client commands and edits budgets and duplicate detection.
- A loopback-only `GET /kestrel/status` endpoint and dashboard showing task
  budgets, upstream connectivity, latency percentiles and recent requests.
- Eight languages across the README, website and desktop app, with system
  light and dark themes, new artwork, a terminal demo and desktop screenshots.
- `kestrel init` writes the environment file, Codex profile and OpenCode
  configuration. Local replay tests cover Claude Code, Codex and OpenCode.
- A reproducible benchmark. On one Apple M5 with a local mock, median overhead
  was +51 µs p50 JSON and +82 µs p50 SSE, with 15.3k / 7.4k req/s respectively
  and 3.6–5.8 MiB RSS. See the [methodology](README.md#overhead).
- A combined CLI and desktop release with per-archive checksums and a shared
  SHA256SUMS.txt, plus contribution and security guides.

### Changed

- CLI archives use platform names within each release. The installer still
  supports the v0.1.0 and v0.1.1 asset names and explains how to update PATH.
- Rust 1.88 is the declared minimum and is checked in CI.
- Budget and duplicate rejections now return HTTP 400 with actionable flag
  guidance and `x-should-retry: false` to avoid client retry loops.
  Connection failures return 502 when retries run out.

### Fixed

- Count input tokens reported by Anthropic at the start of an SSE stream.
- Explain missing upstream settings, redundant URL suffixes and busy ports
  on startup, and warn when the upstream cannot be reached.

## [0.1.1] - 2026-12-21

### Fixed

- Include `x-api-key` alongside `Authorization` when isolating task budgets
  and duplicate request digests. Clients using different Anthropic keys
  no longer share a task budget or block one another's identical requests.

## [0.1.0] - 2026-12-21

### Added

- Initial Rust gateway for one OpenAI- or Anthropic-compatible upstream.
  Loopback binding by default, credential forwarding, request and task
  limits, duplicate detection and bounded connection retries.
- JSON and SSE forwarding, interrupted-stream and empty tool-call checks,
  structured usage logs, a health endpoint and local integration tests.
- CLI archives for three platforms, checksums, shell installer, Docker
  Compose, deployment documentation and a static website.

[Unreleased]: https://github.com/wnzai/kestrel/compare/v0.6.0...HEAD
[0.6.0]: https://github.com/wnzai/kestrel/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/wnzai/kestrel/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/wnzai/kestrel/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/wnzai/kestrel/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/wnzai/kestrel/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/wnzai/kestrel/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/wnzai/kestrel/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/wnzai/kestrel/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/wnzai/kestrel/releases/tag/v0.1.0
