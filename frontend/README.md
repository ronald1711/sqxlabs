# Dashboard frontend

The dashboard sources live in `assets/`; browser regression tests live in `tests/`.
Run every JavaScript syntax and regression check from any directory:

```sh
node /path/to/sqxlabs/frontend/check.cjs
```

From the repository root, start the application with `cargo run -p sqx-cli -- serve`.
Rust embeds these assets at compile time. Rebuild/restart after editing assets.
There is no Node dependency installation, frontend build step, or separate frontend
server. Node is needed only for checks. URLs and the existing UI are unchanged.

Tests execute production functions with DOM/transport doubles; they are not
full-browser accessibility or rendering tests. Some legacy tests depend on source
section markers. Keep those markers stable until those tests are migrated.

See [architecture and API contract](../ARCHITECTURE.md).
