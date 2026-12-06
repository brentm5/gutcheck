# Language and distribution

> **Status:** draft.

`gutcheck` is written in Rust and ships as a single static binary.

## Libraries

| Need                            | Crate                                                                                                                                                                                   |
| ------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| CLI framework                   | [usage-rs](https://usage.jdx.dev/rust/quickstart) 7.3.0: typed parsing, help and generated Usage metadata                                                                               |
| Async runtime                   | [tokio](https://crates.io/crates/tokio)                                                                                                                                                 |
| HTTP client                     | [reqwest](https://crates.io/crates/reqwest) with rustls (no OpenSSL dependency)                                                                                                         |
| JSON                            | [serde](https://crates.io/crates/serde) and [serde_json](https://crates.io/crates/serde_json)                                                                                           |
| MCP server                      | [rmcp](https://crates.io/crates/rmcp) (official MCP SDK) with the stdio transport                                                                                                       |
| Config file                     | [toml](https://crates.io/crates/toml)                                                                                                                                                   |
| Errors                          | [thiserror](https://crates.io/crates/thiserror)                                                                                                                                         |
| HTTP dates                      | [httpdate](https://crates.io/crates/httpdate), for the date form of `Retry-After`                                                                                                       |
| Request bodies                  | [bytes](https://crates.io/crates/bytes), so a retry doesn't copy the body                                                                                                               |
| API key storage                 | [keyring-core](https://crates.io/crates/keyring-core) with [apple-native-keyring-store](https://crates.io/crates/apple-native-keyring-store) (macOS only, a target-specific dependency) |
| Hidden key prompt               | [rpassword](https://crates.io/crates/rpassword)                                                                                                                                         |
| Spec validation (tests only)    | [jsonschema](https://crates.io/crates/jsonschema), as a dev-dependency                                                                                                                  |
| Snapshot tests (tests only)     | [insta](https://crates.io/crates/insta), as a dev-dependency (MCP tool description and schema)                                                                                          |
| Mock API server (tests only)    | [wiremock](https://crates.io/crates/wiremock), as a dev-dependency                                                                                                                      |
| CLI tests (tests only)          | [assert_cmd](https://crates.io/crates/assert_cmd) and [predicates](https://crates.io/crates/predicates), as dev-dependencies                                                            |
| Table-driven tests (tests only) | [rstest](https://crates.io/crates/rstest), as a dev-dependency                                                                                                                          |
| Temporary files (tests only)    | [tempfile](https://crates.io/crates/tempfile), as a dev-dependency (config files for CLI tests)                                                                                         |

Crate versions are pinned through `Cargo.lock`, not in this doc. How the test crates are used is in [`testing.md`](testing.md).

## Crate layout

One Cargo package with a library and a thin binary. Cargo picks up both files automatically, with no workspace and no extra `Cargo.toml` config.

```text
src/
  lib.rs    the core: API types, local checks, client, retries, config, errors
  cli.rs    usage-rs command declarations and CLI value types
  main.rs   thin: parse args, call the library, map errors to exit codes
  output.rs plain numeric CLI formatting
  mcp.rs    the `gutcheck mcp serve` server and the `gutcheck_ask` tool (rmcp)
  auth.rs   finding the API key (environment, then Keychain) and storing it
tests/      integration tests against the library (including spec validation)
spec/       checked-in copy of TypeSafe's openapi.json
```

- `main.rs` (and the MCP server code it starts) can only use what `lib.rs` makes public, which enforces the "shared core, thin front ends" pattern below.
- Tests in `tests/` import the library directly.
- Code examples in doc comments run as doc tests.
- Keep the public API of `lib.rs` small: only what the CLI and MCP front ends need.

## Patterns

### Async entry point

`rmcp` and `reqwest` both need tokio, so `main` runs every command on a tokio runtime, including one-shot `ask` commands. Use the current-thread runtime unless there's a measured reason not to.

`main` builds the runtime by hand rather than using `#[tokio::main]`, and ends it with `shutdown_background()`. `#[tokio::main]` waits for blocking tasks at exit, which includes DNS lookups that can't be cancelled, so a stuck resolver could keep the process alive long after `timeout`.

### One timeout for the whole operation

The configured `timeout` becomes a single deadline, set when the operation starts and passed down, so time spent before the request (such as waiting on stdin) counts too. The full request-plus-retries future runs under `tokio::time::timeout_at` with that deadline. When it fires, the in-flight request is dropped (cancelled) and the command returns a timeout error. The retry loop itself only enforces `retries` and checks that the next backoff fits in the time left before the deadline. See [`configuration.md`](configuration.md).

### Retries and backoff

Written in-house, not with a retry crate. The rules (exponential backoff from 0.5 s to 5 s, jitter, `Retry-After`) are short, and owning them keeps the timeout behavior exact.

### Typed API models

Hand-written serde types for the request and response, **validated against TypeSafe's OpenAPI spec in tests**.

The types:

- Questions are an enum tagged on `type` (`choice`, `score`, `noul`) with an extra variant that keeps unknown types as raw JSON, so `gutcheck_ask` can pass them through ([`api-client.md`](api-client.md)).
- Answers follow the same pattern.
- The known variants' fields match the API rather than what the CLI sends: `instructions` is an optional `serde_json::Value`, and so are option descriptions, score levels and `noul` meanings. The CLI still builds them from strings. We chose this over strict string fields, which would reject requests the API accepts, and over raw JSON for every question, which would lose the typed local checks. A `null` `instructions` or `noul` meaning is sent as left out; a `null` option description or score level is sent as `null`, for the API to judge. Fields `gutcheck` doesn't read are kept in a flattened map and sent unchanged, so new API fields work without changes.
- A known type that still doesn't fit (for example `noul` criteria with another key) is kept as raw JSON too, and the local checks still apply to it.
- Error bodies get their own types for `400` (`detail`) and `422` (`detail[]` with `loc`, `msg`).

Validating against the spec:

- A copy of the spec is checked in at `spec/openapi.json`, so tests run offline and changes to it show up in review.
- Tests serialize our request types and check them against the spec's `SystemOneRequest` schema with `jsonschema`. Sample responses (fixtures) are checked against `SystemOneResponse` and then deserialized into our types, so both directions are covered.
- A `spec:update` mise task downloads the latest spec from `https://api.typesafe.ai/openapi.json`. When TypeSafe changes the API, updating the spec makes the tests show what broke.
- Updates are manual for now: run `spec:update` before a release, or when TypeSafe announces API changes. There's no automatic check, because the server sends no `ETag` or `Last-Modified` header and `info.version` (currently `0.2.0`) isn't guaranteed to change, so comparing the whole file is the only reliable signal. A scheduled CI job that opens a PR when the file changes is a possible later addition.

Why not generate the types: the spec is OpenAPI 3.1, which the main Rust generator (progenitor) doesn't fully support, and generated types wouldn't include the unknown-type pass-through variant we need. The schema is small, so hand-written types plus spec tests give the same safety with code we control.

### Errors and exit codes

One error enum (with `thiserror`) whose variants match the categories in [`api-client.md`](api-client.md): usage/validation, API rejection, temporary failure, timeout, one for a failure reading or writing the Keychain, plus one for an answer that couldn't be printed and one for internal failures that are neither the input's nor the API's fault (such as failing to encode a request). For now every variant exits with code 1 ([`output-and-exit-codes.md`](output-and-exit-codes.md)), but keeping the categories makes distinct exit codes easy to add later. `main` handles the exit code and the stderr message in one place. Library code never calls `process::exit`.

### API key storage

`src/auth.rs` resolves the key and talks to the Keychain through `keyring-core`'s `Entry`. The macOS store (`apple-native-keyring-store`, the login Keychain through Security.framework) is a `[target.'cfg(target_os = "macos")'.dependencies]` entry, so other platforms build without it and report that no secure store exists. The key goes through the library in process, never through `security` or any command line. `main` creates the store and passes entries into the functions, so tests can pass an entry from `keyring_core::mock` instead; there is no environment variable or global that picks a store. Linux (Secret Service) and Windows would be a second store crate behind the same functions. `rpassword` reads the key without echo for `auth login` on a terminal.

### Shared core, thin front ends

The CLI commands and the MCP server are thin layers over the same core:

```text
cli (usage-rs) ─┐
            ├─► core: build request → local checks → send with retries → typed response
mcp (rmcp) ─┘
```

Command handlers only parse input and format output. Validation, HTTP, retries and error mapping live in the core.

### CLI parsing and specification

The Rust declarations in `src/cli.rs` are the executable CLI's source of truth. `usage-rs` generates help and the `__usage_spec__` endpoint from the same metadata. Version, license, repository and the root description come from Cargo's package environment variables. The checked-in `gutcheck.usage.kdl` is generated with `mise run spec:usage`, and a test compares it with the binary's exported spec. The checked-in file leaves out the version. It lists implemented commands only; future commands stay in the design docs until implemented.

Use `embedded_outcome` so `main` controls the process's exit status: requested help (`-h`, `--help`, `help`), `--version` and spec output print to stdout and exit `0`, and usage errors map to the project's error code `1`. A missing command, such as `gutcheck` or `gutcheck ask` on its own, is a usage error: it prints help to stderr and exits `1`, so a script with an incomplete command fails instead of succeeding silently. Set `unknown_flags = "error"` and `args_override_self = false` on the relevant command declarations to retain strict parsing. CLI-specific value types implement `FromStr`; the duration wrapper reuses the core duration parser. The threshold also declares portable validation so the generated KDL reports the same constraint without exposing conversion-expression errors.

### Plain numeric formatting

The shared CLI formatter in `src/output.rs` uses the single `PLAIN_DECIMAL_PLACES` constant, currently `3`, for both probability and score output. It emits ordinary decimals and trims fractional zeros. Threshold comparisons use the original value, and JSON output bypasses display rounding.

### Configuration loading

Load the TOML file into a settings struct with defaults (`#[serde(default)]`), then apply `--model` and `--timeout` from the parsed CLI on top. The result is a single resolved settings value passed to the core. See [`configuration.md`](configuration.md).

### Embedded skill

The skill Markdown lives in the repo as `skills/gutcheck/SKILL.md` (the path a Claude Code plugin expects) and is compiled in with `include_str!`. `gutcheck skill` writes it to stdout unchanged. See [`agent-skill.md`](agent-skill.md).

## Tooling

| Need      | Choice                                                                   |
| --------- | ------------------------------------------------------------------------ |
| Toolchain | Rust pinned to an exact version in `mise.toml` (with clippy and rustfmt) |
| Format    | `cargo fmt`, as a `fmt:rust` mise task                                   |
| Lint      | `cargo clippy` (warnings as errors), as a `lint:rust` mise task          |
| Test      | `cargo test`, as a `test` mise task                                      |
| API spec  | `spec:update` mise task to refresh `spec/openapi.json`                   |

The pinned version is the latest stable release when it's set. It's bumped on purpose when a new stable ships (about every six weeks), in its own change, together with `rust-version` in `Cargo.toml` and `mise.lock` (`mise run lock`), so any new clippy warnings are fixed in that one change.

## Distribution

[`release.yml`](../.github/workflows/release.yml) builds release binaries and publishes them as GitHub releases ([`development.md`](development.md#releases)).

| Platform | Targets                                                            |
| -------- | ------------------------------------------------------------------ |
| macOS    | `aarch64-apple-darwin`, `x86_64-apple-darwin`                      |
| Linux    | `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` (static) |

License: Apache 2.0 (`LICENSE` at the repo root, `license = "Apache-2.0"` in `Cargo.toml`).

A release has exactly five assets:

- Four raw executables, one per target, named `gutcheck-<os>-<arch>` with no extension: `gutcheck-darwin-arm64`, `gutcheck-darwin-amd64`, `gutcheck-linux-arm64` and `gutcheck-linux-amd64`. `mise run release` maps each target to its name.
- `sha256.sum`, with the SHA256 checksum of each.

There are no archives, per-file checksums or source tarball of our own (GitHub still offers its automatic source downloads). `LICENSE`, `README.md` and `CHANGELOG.md` are in the repository.

Release builds use Cargo's `release` profile with thin LTO and the Rust pinned in `mise.toml`.

Shell completions aren't shipped as files: `gutcheck completion <shell>` prints them ([`cli-interface.md`](cli-interface.md#gutcheck-completion-shell)).

### Verifying a download

Each binary has a signed [build provenance attestation](https://docs.github.com/en/actions/concepts/security/artifact-attestations), which shows that this repository's release workflow built it. Check a downloaded file with the [GitHub CLI](https://cli.github.com/):

```bash
gh attestation verify gutcheck-linux-amd64 \
  --repo brentm5/gutcheck \
  --signer-workflow brentm5/gutcheck/.github/workflows/release.yml
```

It matches the file's contents, so a renamed copy verifies too. `sha256sum --check --ignore-missing sha256.sum` (macOS: `shasum -a 256`) only detects a damaged download. Releases up to v0.1.0 have no attestations.

Install channels:

- **GitHub releases:** download the executable for your platform, rename it to `gutcheck`, make it executable (`chmod +x`) and put it on `PATH`.
- **mise:** `mise use github:brentm5/gutcheck`, which installs from the GitHub releases. mise picks the asset for the platform, names it `gutcheck` and makes it executable.

The macOS binaries aren't signed with a developer certificate or notarized (the linker only signs the Apple silicon one ad hoc). macOS quarantines a file downloaded with a browser and refuses to run it until the attribute is removed (`xattr -d com.apple.quarantine gutcheck`). Downloads by `curl` or mise aren't quarantined.

Not at launch: Windows builds (later), Homebrew, crates.io, other package managers.

Versions, tags and `CHANGELOG.md` come from [release-plz](https://release-plz.dev). The steps are in [`development.md`](development.md#releases).
