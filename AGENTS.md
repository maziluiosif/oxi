# Agent & Repository Rules

Follow [CONTRIBUTING.md](CONTRIBUTING.md) for code layout, testing, and PR conventions.

## Mandatory CI & Release Gate

- **NEVER push directly to `master`.** All changes reach `master` through a pull request
  (`dev` → `master` or the release bot's `release/v*` → `master`), respecting the
  `Protect master` ruleset.
- **CI MUST be 100% green BEFORE merging into `master` or releasing.** Even though
  branch protection requires only the `ci` status check, every job in
  `.github/workflows/ci.yml` (`ci`, `audit`, `macos-check`, `windows-check`,
  `android-check`) MUST succeed before merging a PR into `master`, creating a tag, or
  publishing a release.
  - `.github/workflows/release.yml` enforces waiting for the release branch PR before
    tagging; adding a `verify-ci` job gate in `release.yml` requires pushing with the
    GitHub `workflow` scope (prepared locally on `chore/release-ci-gate`).
  - If any check fails (including `cargo audit`), fix the root cause (or document a
    genuinely unfixable advisory in `.cargo/audit.toml`), push to `dev`, and wait until
    all checks pass before merging.
- **Run local checks before pushing:**
  ```bash
  cargo fmt --all -- --check
  cargo clippy --locked --all-targets -- -D warnings
  cargo test --locked
  ```
- **Sign commits** with DCO (`git commit -s`).

## Browser & Security

- Do not add CAPTCHA solvers, anti-bot bypasses, or access-control workarounds.
- Shut down managed Chromium processes gracefully (`Browser.close`, then `SIGTERM`
  before hard kill on Unix) so persisted cookies and sessions are flushed to disk.
