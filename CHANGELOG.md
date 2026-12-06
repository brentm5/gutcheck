# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.1](https://github.com/brentm5/gutcheck/compare/v0.1.0...v0.1.1) - 2026-12-06

### Added

- name release assets gutcheck-<os>-<arch>
- publish raw binaries in releases instead of archives
- add gutcheck completion to print shell completion scripts

### Other

- simplify the release workflow, early prints and test setup
- run the built binary by its name, not a glob
- attest release binaries and build on the newest runners
- build release assets with mise run release on Ubuntu 24.04
- install bash completion with eval

## [0.1.0](https://github.com/brentm5/gutcheck/releases/tag/v0.1.0) - 2026-12-05

### Added

- publish macOS and Linux binaries with shell completions to GitHub releases

### Other

- leave the version out of the committed Usage spec
- let mise.toml decide which tools the workflows install
- open release pull requests and tag releases with release-plz
