# Frontend and backend boundaries

## Distribution and development

SqxLabs remains one Cargo workspace and one locally served application. The
frontend lives in `frontend/assets` with its own test runner and regression tests.
`sqx-web` embeds the assets with `include_str!`; deployment needs no Node runtime
or external asset directory. Build from the repository checkout, which must include
`frontend/`. Standalone publication of the web crate is not currently supported.

## Backend responsibilities

- `transport`: listener, connection permits, HTTP responses and limits.
- `security`: pure loopback/Host/Origin gate.
- `http`: bounded request parsing and dispatch.
- `query` and `routes`: existing query decoding, API validation and endpoint map.
- `data`, `datasets`, `config`: source selection, imports and research configuration.
- `databank`, `projects`, `profiles`: local selection and settings persistence.
- `analysis`, `search`, `execution`, `robustness`: feature request adapters.
- `assistant`, `experiments`, `research`, `recovery`: archived research and recovery.
- `calendar_settings`, `mcp_settings`: existing configuration adapters.

The crate root owns shared private state/types and wires these modules together.
Handlers remain private to the crate. This is a module boundary, not a stable Rust
handler API. The public `serve` signature remains unchanged.

`sqx-project` and `sqx-pipeline` already provide shared application workflows for
CLI, MCP and web: archive publication, trial journaling, replay and recovery.
Executable identity lookup is centralized in `sqx-project::archive` and reused by
CLI, web and pipeline recovery. The web process still caches its startup identity
and verifies engine bytes against it before retention. Calculations remain in the
existing engine crates; this refactor does not add a competing service layer.

Remaining coupling: feature handlers share crate-private types/helpers, the
frontend still has global functions and inline HTML scripts, and some interface
orchestration remains specific to each entry point. These can be extracted in
smaller changes without changing archive or wire formats.

## API compatibility contract

The authoritative endpoint map is `crates/sqx-web/src/routes.rs`. All current paths,
methods, query decoding, JSON fields and default values are preserved. There is no
new API version, authentication mechanism or asynchronous job protocol.

- GET requests return assets, source information, saved research or backups.
- POST API requests require `application/json`. Existing handler validation and
  error shapes remain unchanged. Many domain errors are JSON `error` fields with
  HTTP 200; clients must inspect the payload, not only HTTP status.
- Transport rejection retains existing HTTP error statuses. Unknown routes return
  404; only GET and POST are supported by the transport.
- The loopback peer requirement, exact Host and Origin checks, header/body limits,
  connection cap and timeouts remain in force, including opt-in external Host use.
- Research uses existing identifiers (`run_id`, `experiment_id`, `job_id` and
  request IDs) and route-specific status/replay/resume operations. An uncertain
  response does not prove failure: inspect/recover the existing record rather than
  automatically creating another research attempt.
- Backup downloads and restores preserve raw JSON text. Do not parse and stringify
  it in the browser: numeric changes can invalidate content identities.
- Archive schemas are unchanged. Historical archives remain inspectable, but a
  newly built executable has a new identity. Exact replay still requires the
  recorded executable. This refactor does not bypass that check.

## Verification

Run `node frontend/check.cjs` for frontend checks. The existing full reliability
entry points remain `bash ci/check.sh debug` and `bash ci/check.sh release`, followed
by `node ci/check-profile-parity.cjs target/debug/sqx-cli target/release/sqx-cli`.
These gates include workspace tests/builds, Python tests and independent arithmetic
fixtures. They establish regression coverage, not independent broker certification.
