# CI, releases, and installation

## Continuous integration

`.github/workflows/ci.yml` runs on pull requests, pushes to `main`, manually,
and as a reusable release gate. Jobs check formatting, Clippy with warnings as
errors, the Cargo suite including ignored Neovim/Fish tests, optimized daemon/API/
attention/popup/recovery acceptance, ShellCheck, Actionlint, packaging and installer regressions,
and the original source installer. A separate job checks the Rust 1.85 minimum
supported version with the committed lockfile.

The job installs Neovim, Fish and terminfo. Native image rendering, graphical
Kitty captures, interactive SSH capture, and host final-logout policy are not
claimed as tested. Benchmarks are not pass/fail gates on variable shared runners.
No Cargo registry publishing, container deployment, service activation or host
login-policy changes are performed.

Actions are pinned to commit SHAs; Dependabot proposes GitHub Action updates.
PR jobs have read-only contents permission and no release token. Only the release
publication job gets `contents: write`; GitHub's automatic token is sufficient.
No personal access token or repository secret is required by the workflows.

## Release a version

The project currently has no declared license. Publishing release assets does not
grant an open-source license. Only the owner can choose licensing terms; this
delivery setup does not assume a license or change ownership terms.

1. Update `Cargo.toml`'s package version and regenerate the root package entry in
   `Cargo.lock` using Cargo. Commit both to `main` after normal review.
2. Wait for CI to pass. Choose a tag exactly matching the manifest, e.g. `v0.1.0`.
3. Create and push that tag:

   ```sh
   git switch main
   git pull --ff-only
   git tag -a v0.1.0 -m 'Weave v0.1.0'
   git push origin v0.1.0
   ```

The release workflow requires a commit reachable from `main`, validates the
version, runs CI, then independently tests and packages optimized binaries on
native Ubuntu runners:

| Asset target | Build host | Runtime baseline |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | Ubuntu 22.04 | Linux x86-64, glibc 2.35+ |
| `aarch64-unknown-linux-gnu` | Ubuntu 24.04 ARM64 | Linux ARM64, glibc 2.39+ |

Python 3.12 is selected explicitly because the packaging tool uses `tomllib`.
Each archive contains `bin/weave`, the README, compatibility/development docs,
and the optional systemd user unit. The matching `.tar.gz.sha256` verifies the
archive. The release also includes the installer at the tagged revision.

Only after both builds and installer tests succeed does the workflow create a
draft with generated release notes, upload all assets, read back their names,
and publish. Tags containing a prerelease suffix produce prereleases and do not
replace the latest stable release. Stable releases are deliberately marked latest;
do not push an older maintenance version unless it should become the default.
Release notes are categorized using `.github/release.yml`.

A rerun refuses to replace an existing release. If upload/publication failed,
inspect the draft and run logs before deliberately removing that draft and
rerunning. Never move a published version tag or silently replace its assets.

## Install or upgrade

The root `install.sh` downloads binaries; `scripts/install.sh` retains its existing
source-build behavior. Prefer downloading the root installer from a specific
release and inspecting it before execution. Running it with no `--version` selects
the latest stable release. `--version v0.2.0-rc.1` permits an explicit prerelease.

```sh
sh install.sh --version v0.1.0
sh install.sh --version v0.1.0 --prefix "$HOME/tools/weave"
```

For an offline installation, download the archive for your architecture and its
adjacent `.sha256` file from the same release:

```sh
sh install.sh --version v0.1.0 \
  --archive ./weave-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
```

The installer checks the digest, extracts named files without trusting archive
paths, checks the executable's version, then atomically replaces the binary.
Checksums detect corruption, not a compromised release publisher; use trusted
GitHub release URLs. It runs the binary to verify host compatibility before
changing the installed executable. Musl systems are rejected; unsupported glibc
versions fail before installation.

End sessions and run `weave shutdown` using the old binary before upgrading.
The installer intentionally does not destroy active sessions for you. It does not
use sudo, change PATH/login policy, or enable/restart a service. The supplied user
unit assumes `~/.local/bin/weave`; adapt `ExecStart` and `Documentation` yourself
when using another prefix. See the README for manual systemd setup.

## Verify packaging locally

Python 3.11+ is required for these development commands:

```sh
cargo build --release --locked
python3 scripts/package_release.py --tag v0.1.0 \
  --target x86_64-unknown-linux-gnu --binary target/release/weave
python3 scripts/test_installer.py --tag v0.1.0 \
  --archive dist/weave-v0.1.0-x86_64-unknown-linux-gnu.tar.gz
```

Match the tag to the manifest and the target to the native build machine. A
local archive inherits the local machine's libc baseline; it is not a substitute
for binaries built by the documented release runners. Generated `dist/` files
must not be committed.
