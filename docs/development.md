# Development

## Tooling

[mise](https://mise.jdx.dev/) manages the project's tool versions and task definitions. Both live in `mise.toml` at the repo root, and [`mise.lock`](#mise-lock) records the resolved tool versions, download URLs and checksums.

```bash
mise install    # install the pinned tools
mise tasks      # list available tasks
```

| Tool                                                 | Purpose                                                                                      | Config               |
| ---------------------------------------------------- | -------------------------------------------------------------------------------------------- | -------------------- |
| [rumdl](https://github.com/rvben/rumdl)              | Lint and format Markdown                                                                     | `.rumdl.toml`        |
| Rust (with clippy and rustfmt)                       | Build, lint and format the CLI                                                               | `Cargo.toml`         |
| [Usage](https://usage.jdx.dev/guide/getting-started) | Validate the CLI spec, generate docs and check the parser against the spec                   | `gutcheck.usage.kdl` |
| [jq](https://jqlang.org/)                            | Check and pretty-print the downloaded OpenAPI spec, and check JSON in the manual evaluations | —                    |

Rust is pinned in `mise.toml`; see [`language-and-distribution.md`](language-and-distribution.md) for libraries and patterns.

```bash
cargo build                   # build a debug binary
cargo run -- --version        # run it
```

## Tasks

| Task                   | What it does                                                                                         |
| ---------------------- | ---------------------------------------------------------------------------------------------------- |
| `mise run lint`        | Run all linters                                                                                      |
| `mise run fmt`         | Run all formatters                                                                                   |
| `mise run lint:md`     | Lint Markdown with `rumdl check`                                                                     |
| `mise run fmt:md`      | Format Markdown with `rumdl fmt`                                                                     |
| `mise run lint:rust`   | Lint Rust with `cargo clippy` (warnings are errors)                                                  |
| `mise run lint:usage`  | Validate `gutcheck.usage.kdl`, treating warnings as errors                                           |
| `mise run fmt:rust`    | Format Rust with `cargo fmt`                                                                         |
| `mise run build`       | Build the release binary at `target/release/gutcheck` with `cargo build --release`                   |
| `mise run release`     | Build a release asset, `dist/gutcheck-<os>-<arch>`, for `CARGO_BUILD_TARGET` or this machine         |
| `mise run test`        | Run all tests with `cargo test`                                                                      |
| `mise run eval`        | Run the manual evaluation suite against the real API ([`testing.md`](testing.md#manual-evaluations)) |
| `mise run lock`        | Update `mise.lock` for Linux and macOS after changing a tool version in `mise.toml`                  |
| `mise run spec:usage`  | Regenerate the Usage spec from the executable's Rust declarations                                    |
| `mise run spec:update` | Download the latest OpenAPI spec to `spec/openapi.json`, pretty-printed with `jq`                    |

`lint` and `fmt` are umbrella tasks. As new tools are added, each gets its own `lint:<name>` and `fmt:<name>` task, which the umbrella tasks depend on.

## Usage specification

Usage 7.3.0 is pinned in `mise.toml`. `mise run lint` includes `usage lint --warnings-as-errors gutcheck.usage.kdl` through `lint:usage`.

The executable uses `usage-rs` 7.3.0. `src/cli.rs` defines its parser and metadata, and the binary exports them through `__usage_spec__`. Package metadata comes from Cargo. The checked-in spec leaves out the version, which `spec:usage` removes. Regenerate it after changing the CLI or other package metadata:

```bash
mise run spec:usage
```

A test compares the checked-in file with the binary's export, apart from the version, so stale declarations or package metadata fail the test suite. The generated file lists only implemented commands; planned commands remain in the design docs. Generate a reference without calling the API:

```bash
mise exec -- usage generate markdown --file gutcheck.usage.kdl --out-file /tmp/gutcheck-cli.md
```

Shell completions don't come from the spec file: `gutcheck completion <shell>` prints them ([`cli-interface.md`](cli-interface.md#gutcheck-completion-shell)).

Inspect argument binding and flag dependencies with `explain`; it reports errors in the result even when the explain command itself succeeds:

```bash
mise exec -- usage explain --file gutcheck.usage.kdl -- gutcheck ask noul "The message is urgent" --boolean
```

## mise lock

`mise.lock` pins each tool in `mise.toml` to an exact version and, where the tool's backend supports it, the download URL and checksum for each platform. It covers `linux-x64`, `linux-arm64`, `macos-x64` and `macos-arm64`.

| Tool  | What the lockfile records                                                          |
| ----- | ---------------------------------------------------------------------------------- |
| jq    | Version, plus URL, checksum and GitHub attestation for each platform               |
| rumdl | Version, plus URL, checksum and GitHub attestation for each platform               |
| Usage | Version, plus URL, checksum and Sigstore signer for each platform                  |
| Rust  | Version and components only; rustup installs it, so there are no URLs or checksums |

`mise install` reads the lockfile as usual. After changing a version in `mise.toml`, update the lockfile and commit both files together:

```bash
mise run lock
```

The task keeps the platform list in one place. CI installs with `mise install --locked`, so it fails when `mise.lock` is stale, for example when `mise.toml` asks for a version the lockfile doesn't have.

## Markdown style

- Rumdl's default rules apply, except MD013 (line length), which is disabled. Each paragraph stays on one line, and editors handle soft wrapping.
- MD060 (table alignment) is turned on with the `aligned` style, so `mise run fmt` pads table columns to line up.
- Run `mise run fmt` before committing.

## CI

GitHub Actions runs [`.github/workflows/ci.yml`](../.github/workflows/ci.yml) on every pull request and on pushes to `main`. This workflow builds on Linux only (the [release workflows](#releases) are separate): one job on `ubuntu-latest`, with no macOS or Windows jobs and no OS matrix. The job times out after 30 minutes.

1. [`jdx/mise-action`](https://github.com/jdx/mise-action) runs `mise install --locked`, so CI installs exactly what `mise.lock` records, with no separately pinned toolchain. It switches to `--locked` on its own when it finds `mise.lock`, and includes the lockfile in its cache key. This puts the Usage CLI on `PATH` for the parser conformance test.
2. [`Swatinem/rust-cache`](https://github.com/Swatinem/rust-cache) caches the cargo registry and `target/`. Only runs on `main` save the cache (`save-if`); pull requests restore it but never write their own. `mise-action` caches the mise installs.
3. `mise run lint`, then `mise run test`. The job fails if either fails.

A new push to a pull request cancels that pull request's older run. New pushes do not cancel an in-progress run on `main`, though a pending one can still be replaced by a newer run. The workflow sets `CARGO_PROFILE_DEV_DEBUG=line-tables-only` to keep `target/` and the cache small, and `CARGO_TERM_COLOR=always` for readable logs.

CI never calls the live API and needs no secrets ([`testing.md`](testing.md)).

Workflows pin every action to an exact commit SHA, never a tag, with the version in a trailing comment (for example `actions/checkout@<sha> # v7.0.1`).

## Releases

[release-plz](https://release-plz.dev) decides the version, writes `CHANGELOG.md` and pushes the tag; [`release.yml`](../.github/workflows/release.yml) builds the tag and publishes the GitHub release. Nothing is published to crates.io. What a release contains is in [`language-and-distribution.md`](language-and-distribution.md#distribution).

### Cutting a release

1. Merge pull requests into `main` as usual, with [conventional commits](https://www.conventionalcommits.org/).
2. [`release-plz.yml`](../.github/workflows/release-plz.yml) opens or updates a release pull request titled `chore: release vX.Y.Z`. It bumps the version in `Cargo.toml` and `Cargo.lock`, and adds the `CHANGELOG.md` section.
3. Review it, and check that `spec/openapi.json` is current (`mise run spec:update`, in a separate pull request if it changed).
4. Merge it with a merge commit. release-plz pushes the `vX.Y.Z` tag.
5. The tag starts [`release.yml`](../.github/workflows/release.yml), which builds the four targets and publishes the GitHub release, with the changelog section as its title and notes.
6. Check the result, for example with `mise use github:brentm5/gutcheck`.

To change the changelog text, commit to the release branch right before merging. release-plz doesn't overwrite a person's commit: at the next push to `main` it closes that pull request and opens a new one without the edit.

### Versions and changelog

- Before 1.0.0, `feat` and `fix` bump the patch version (0.1.0 to 0.1.1), and a breaking change (`feat!:` or a `BREAKING CHANGE:` footer) bumps the minor version (0.1.1 to 0.2.0).
- Any change to a file in the package, docs included, makes release-plz propose a release. Merge it when you want one.
- `feat` commits are listed under "Added", `fix` under "Fixed", and the other conventional types under "Other". Other commits are left out, including merge commits and the history from before the convention. [`release-plz.toml`](../release-plz.toml) holds these git-cliff settings.
- The first release is `v0.1.0`, the version already in `Cargo.toml`: with no tag yet, release-plz releases it without a bump.
- `CHANGELOG.md` is generated, so `rumdl` skips it.

### Pre-releases and tag checks

A tag's version must match the version in `Cargo.toml`, or the release workflow fails before building. A version with a pre-release suffix (`0.2.0-rc.1`) is published as a GitHub pre-release. `CHANGELOG.md` must have a section for the version, or publishing fails. release-plz doesn't start a pre-release series by itself.

### The release workflow

[`release.yml`](../.github/workflows/release.yml) is written by hand. It has two jobs:

1. **Build**, once per target, each on a runner of that architecture. It installs the tools in `mise.toml`, which include the musl targets, and runs `mise run release` with no cache, naming the target in `CARGO_BUILD_TARGET`. Linux targets also install `musl-tools`. It then runs the binary, checks that a Linux binary is statically linked, and uploads it as a workflow artifact.
2. **Publish**, for tags only. It writes `sha256.sum`, attests the build provenance of the binaries listed in it with [`actions/attest`](https://github.com/actions/attest), and creates the release with `gh release create`. A failed attestation publishes nothing. It is the only job with write permissions: `contents`, `id-token` and `attestations`.

### Dry run

`release.yml` also runs on every pull request, where only the build job runs: all four binaries are built and uploaded as workflow artifacts. It publishes nothing.

### If something fails

- release-plz failed after a release pull request was merged: re-run that failed run. A later run won't tag, because only the push that merged the release pull request does.
- A release build failed after the tag was pushed: nothing is published. Re-run the failed jobs. If the code needs a fix, release a new version.

### One-time setup

release-plz needs a [fine-grained personal access token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens#creating-a-fine-grained-personal-access-token) in the repository secret `RELEASE_PLZ_TOKEN`. The default `GITHUB_TOKEN` won't do: tags and pull requests made with it start no workflows, so the release would never build and the release pull request would get no CI.

1. In GitHub, open Settings, Developer settings, Personal access tokens, Fine-grained tokens, and generate a token.
2. Resource owner `brentm5`; repository access "Only select repositories", `gutcheck`.
3. Repository permissions: **Contents** read and write, **Pull requests** read and write. GitHub adds **Metadata** read-only. Nothing else.
4. Store it with `gh secret set RELEASE_PLZ_TOKEN --repo brentm5/gutcheck`, which prompts for the value.

The release pull request and tags are made as the token's owner. When the token expires, release-plz fails; generate a new one and set the secret again. Because the token creates the pull request, the repository setting "Allow GitHub Actions to create and approve pull requests" can stay off.
