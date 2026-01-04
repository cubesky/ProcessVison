# Releasing Process-Vison (GitHub Tags → GitHub Release)

This repo ships releases via GitHub Actions: when you push a version tag, CI builds a Linux release binary and publishes a GitHub Release with the artifact attached.

## How it works

- Workflow: `.github/workflows/release.yml`
- Trigger: `git push` of tags matching `v*` (for example `v0.1.0`)
- Output artifacts (attached to the GitHub Release):
  - `process-vison-<tag>-x86_64-unknown-linux-gnu.tar.gz`
  - `process-vison-<tag>-x86_64-unknown-linux-gnu.tar.gz.sha256`

## Pre-flight checklist (recommended)

1. Confirm `Cargo.toml` version
   - Update `version = "..."` under `[package]`.
   - Convention: use the same version as the tag (e.g. tag `v0.1.0` ↔ Cargo version `0.1.0`).

2. Ensure the release build passes locally (WSL/Linux)

   ```bash
   cargo test
   cargo build --release
   ```

3. Confirm the repository allows the workflow token to publish releases
   - The workflow needs `permissions: contents: write`.
   - In GitHub repo settings, ensure Actions are enabled.

## Create a release

From a clean main branch (or whatever your release branch is):

```bash
git pull

git tag v0.1.0
# or: git tag -a v0.1.0 -m "v0.1.0"

git push origin v0.1.0
```

Then:

1. Go to GitHub → **Actions** → confirm the **Release** workflow succeeded.
2. Go to GitHub → **Releases** → a Release for `v0.1.0` should exist.
3. Download the attached `.tar.gz` + `.sha256`.

## Using the published artifact

On a Linux host:

```bash
tar -xzf process-vison-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
sudo install -m 0755 process-vison /usr/local/bin/process-vison
process-vison --version
```

Verify the checksum:

```bash
sha256sum -c process-vison-v0.1.0-x86_64-unknown-linux-gnu.tar.gz.sha256
```

## Notes / FAQ

- **Why only Linux?**
  - The daemon depends on Unix primitives (`nix`, signals, daemonization) and is intended for Linux/WSL.

- **OpenSSL dependency on CI**
  - The CI workflow installs `pkg-config` and `libssl-dev` because `reqwest`’s default TLS backend typically links against OpenSSL on Ubuntu runners.

- **Want tags without `v` prefix?**
  - Update `.github/workflows/release.yml` trigger from `v*` to your preferred pattern (for example `'*'` or `[0-9]+.[0-9]+.[0-9]+`).

- **Want multi-arch / musl builds?**
  - Extend the workflow with a build matrix and cross toolchains (e.g. `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-gnu`).
