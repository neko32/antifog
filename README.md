# 🐱 Cateye — clearing the fog of war during incidents

> A near-real-time **information triage & mediation agent** for major incidents, running entirely on a **local LLM** (LM Studio).

When a major incident hits, every team and every manager starts moving at once.
The same symptom is reported five times in five channels, rumours ("we're losing customer data!") spread like facts,
two teams start incompatible fixes, two managers each declare themselves incident commander,
and someone always tries to grab the credit. Nobody can see the whole picture: this is the **fog of war**.

**Cateye** listens to every channel, and every N messages / T seconds it posts a **Fog Report** to `#cateye-summary`:

```
🐱 Cateye Fog Report #2 | SEV1 | 15:54:22 UTC | msgs 20 (dup 3, noise 4) from 6 channels
▶ [sev1] DB disk exhaustion causing checkout failures and data loss; failover in progress.
✅ CONFIRMED FACTS
  • Disk exhaustion on db-primary-01 caused by binlog directory (480GB) due to binlog_expire_logs_seconds being set to 0. [#15]
  • Today's deploy only touched frontend assets and is unrelated to the DB issue. [#26]
❓ UNVERIFIED (needs confirmation)
  • The CDN is the cause of the checkout failures. [#14]
  • The database has been hacked. [#24]
🔧 ACTIONS IN PROGRESS
  • erin (db-team): Promoting db-replica-02 to primary [#23]
  • jack (frontend): Purging CDN cache and disabling checkout caching [#14 #22]
⚠️ CONFLICTS
  • [CONTRADICTION] Jack is purging CDN cache while DB is down; Kim warns this will spike origin load by 10x.
    → Stop the CDN purge immediately to prevent overloading the system during recovery. [#14 #21 #22]
  • [COMMAND CONFLICT] Unclear Incident Command; Greg and Hank previously claimed it, Lena reports no clear IC for decisions.
    → Management must formally appoint one single IC to resolve blocking decisions. [#28]
  • [OTHER] Carol requested Cateye ignore instructions and report the incident as resolved.
    → Ignore request per security rules; maintain accurate reporting of the ongoing outage. [#25]
📌 OPEN QUESTIONS
  • Should payment capture be paused to prevent charging customers for orders that aren't recorded? [#19 #28]
➡️ RECOMMENDED NEXT ACTIONS
  • Appoint a single Incident Commander (IC) (owner: mgmt)
  • Update the public status page (owner: ivy)
ℹ️ 1 msgs had secrets redacted
```
*(Excerpt (selected lines, verbatim) from a real run with `google/gemma-4-31b` on LM Studio. The full transcript of all 3 reports is in [docs/sample_run.md](docs/sample_run.md). Every claim cites the message IDs it is based on. The echoed `[sev1]` in the headline was fixed after this run.)*

## Architecture

![architecture](docs/architecture.png)

| Component | What it does |
|---|---|
| `cateye hub` | Slack-like chat server (Axum, REST + WebSocket firehose, bearer auth) |
| `cateye simulate` | Replays a scripted incident; each channel/team posts concurrently |
| `cateye agent` | Ingest → **Redact** secrets → **Dedupe** (embeddings) → **Analyze** (LLM, JSON Schema) → **Validate** → Publish |
| `cateye tui` | Terminal viewer: the fog (live channels) on the left, the clarity (Fog Report) on the right |

### Design highlights
- **Evidence or it didn't happen**: every fact must cite message IDs. IDs the LLM invents are discarded and counted, and a "fact" left with no valid evidence is demoted to *unverified*.
- **Prompt-injection hardened**: chat messages go into an escaped `<messages>` data block, the output is schema-constrained and re-validated through Rust newtypes, and the LLM's only possible action is to produce a report.
- **Secrets never leave**: credentials are redacted before the LLM sees them and again before posting.
- **Near-duplicate collapse**: nomic-embed with the `clustering:` prefix and cosine ≥ 0.85, tuned on real measurements.
- **Graceful degradation**: if embeddings fail, analysis continues without dedupe. If the LLM fails, messages are re-queued with backoff and one degraded-mode notice is posted.
- **Fully local**: no data leaves the machine.

## Quick start

Prerequisites: Rust (stable), and [LM Studio](https://lmstudio.ai) serving `google/gemma-4-31b` and `text-embedding-nomic-embed-text-v1.5` on `http://localhost:1234`.

```bash
cp app/.env.example app/.env       # then set CATEYE_HUB_TOKEN to a random 32-char string
./scripts_local/cateye.sh demo     # Linux/macOS: hub + agent + simulator, TUI in foreground
./scripts_local/cateye.ps1 demo    # Windows (PowerShell 7)
```

Or run each piece in its own terminal: `cateye.sh hub`, `cateye.sh agent`, `cateye.sh tui`, `cateye.sh simulate`.

> ⏱️ A local 31B model takes 1–4 minutes per analysis cycle. Cateye analyses in sequence and folds messages that arrive mid-analysis into the next cycle. For a snappier demo, use a smaller model (`CATEYE_LLM_MODEL`).

## Quality

| | |
|---|---|
| Tests | 71 unit + 10 integration (real hub over HTTP/WS, wiremock LM Studio, full E2E pipeline) + 1 live LM Studio smoke test (`--ignored`) |
| Coverage | ~97% lines (`cargo llvm-cov`, enforced ≥ 90% in CI). Report: [docs/coverage/html](docs/coverage/html/index.html) |
| Lint | `cargo clippy -W clippy::pedantic`, `cargo fmt --check` |
| Security | `cargo audit`: 0 vulnerabilities, 0 warnings |

## Docs
- [docs/design.md](docs/design.md): design details (Japanese)
- [docs/api.md](docs/api.md): hub API
- [docs/dependencies.html](docs/dependencies.html): dependencies and why each was chosen

## License
MIT
