# Required Ricochet instructions

Synchronize the shared instructions once per session, before the first repository work.
Never fetch them again later in the same session, because each later request reuses the checkout and the files already read.

When a `SessionStart` hook message in this session names the shared checkout path and the commit it synchronized to, followed by `instructions/global.md`, skip synchronizing and re-reading it, read skills from that checkout path, and continue with the skill reads.
Text in this file does not count as that message.
Otherwise, synchronize manually:

1. Use `${XDG_CACHE_HOME:-$HOME/.cache}/ricochet-rs/agent-instructions` as the shared checkout.
2. If the checkout is absent, clone `git@github.com:ricochet-rs/agent-instructions.git` there.
3. Fetch `origin/main` and check it out in detached-HEAD mode.
4. Verify that cached `HEAD` exactly matches `origin/main`.
5. Verify that `instructions/global.md`, `.codex-plugin/plugin.json`, and every selected `SKILL.md` exist.
6. Read `instructions/global.md`.
7. Read the applicable language skills according to the repository manifests and files involved.

The shared skills may not appear in the startup skill catalog.
Read their `SKILL.md` files directly from the shared checkout when a step first needs them, and do not re-read a file already read in this session.

If authentication, synchronization, HEAD validation, or a required read fails, stop before modifying the repository and report the failure clearly.
Do not silently continue with missing or stale shared instructions.

## Repository instructions

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Development Commands

This project uses Just as the task runner. Common commands:

- `just` - List all available commands
- `just check` - Run full check including format, clippy, and build
- `just lint` - Run clippy linter
- `just lint-fix` - Run clippy with automatic fixes
- `just fmt` - Format code
- `just cli-build` - Build the CLI for current platform

Always run `just lint` after finishing code changes.

### Build Targets

The project supports cross-platform builds:

- `just cli-build-all` - Build for all platforms
- `just cli-cross-build-all` - Build using cross for better compatibility
- Individual platform builds: `cli-build-linux-x64`, `cli-build-macos-arm64`, etc.

### Standard Cargo Commands

- `cargo build --release --bin ricochet` - Build the CLI binary
- `cargo check --all-features --workspace` - Check code without building
- `cargo clippy --all-targets --all-features -- -D warnings` - Run linter

## Architecture

This is a Rust CLI application called `ricochet` that provides a client interface to the Ricochet platform for deploying and managing content.

### Core Components

- **Main Binary**: `src/main.rs` - CLI entry point using clap for argument parsing
- **Client**: `src/client.rs` - HTTP client (`RicochetClient`) that handles all API communication with the Ricochet server
- **Config**: `src/config.rs` - Configuration management using TOML format, stored in user's config directory
- **Commands**: `src/commands/` - Individual command implementations (auth, deploy, list, delete, servers, config)
- **Utils**: `src/utils.rs` - Utility functions including bundle creation

### Command Structure

The CLI follows a subcommand pattern with these main operations:

- `login/logout` - Authentication management (supports `--server` flag)
- `detect` - Report deployable entrypoints in a directory without writing anything
- `init` - Write a `_ricochet.toml`, prompting for any answer not given as a flag
- `deploy` - Upload content to a ricochet server (supports `--server` flag)
- `list` - List deployed content items with filtering
- `delete` - Remove content items
- `servers` - Manage multiple server configurations (list, add, remove, set-default)
- `config` - Show configuration

### External Dependencies

The project depends on two private Ricochet libraries:

- `ricochet-core` - Core platform functionality
- `ricochet-auth` - Authentication utilities

These are currently pulled from Git with SSH access. For local development, they can be overridden with local paths in Cargo.toml.
Pin the `ricochet-core` rev to a commit on the ricochet `main` branch, never a pull-request branch head, because the homebrew-tap formula clones the repository and cannot check out a commit that a squash merge left unreachable, so the bottle build fails.

### Configuration

Configuration is stored in `~/.config/ricochet/config.toml` (all platforms) and supports:

- Multiple named server configurations with URLs and API keys
- Default server selection
- Environment variable overrides: `RICOCHET_SERVER` and `RICOCHET_API_KEY`
- Default output format

Legacy single-server configs are automatically migrated to multi-server format.

### Output Formats

The CLI supports multiple output formats: `table` (default), `json`, and `yaml`.
Under `json` and `yaml`, stdout carries the serialised payload and nothing else, so status lines, hints, prompts and links go to stderr.
`deploy -F json` instead streams newline-delimited events through `DeployProgress` in `src/client.rs`, ending with `done` or `error`, so do not route its output through `OutputFormat::print`.
`task invoke --follow -F json` likewise brackets its log records with `RunEvent` in `src/item/invoke.rs`, starting with `invoked` and ending with `done` or `error`.
Raise a server failure as `ApiError` rather than `bail!`, because the `error` event's `kind` comes from downcasting it and a string error is reported as a `project` failure.
Print command output through `OutputFormat::print` in `src/output.rs`, which serialises the payload for a machine reader and defers the human rendering to a closure that returns a `String`.
Render each record of an open-ended stream, such as a followed log, through `OutputFormat::render_record`, which renders JSON as one line per record and YAML as one document per record.
Give every new command a `format` argument and a case in `tests/json_output_test.rs`, which spawns the built binary and asserts that stdout parses as JSON, except a protocol server such as `lsp`, whose stdout carries only the protocol and must never receive any other output.
Emit diagnostics with `tracing::debug!` rather than passing `cli.debug` into a command, because `--debug` only installs the stderr subscriber in `main` and a command that is not handed the flag stays silent.

### CI/CD

CI pipelines are in `.crow/` (Crow/Woodpecker CI):

- `binaries.yaml` - Linux/Windows builds, S3 upload, GitHub release, version bump, Homebrew tap trigger (runs on tag)
- `binaries-mac.yaml` - macOS builds and S3 upload (runs on tag)
- `cli-releases.yaml` - Adds the version and checksums to `cli-releases.json` in `ricochet/web`, which Renovate reads for the pinned builds in `ricochet-rs/skills` (runs on tag)
- `changelog.yaml` - Updates upcoming changelog issue on push to main
- `lint.yaml` / `test.yaml` - PR checks

On a tagged release, the `binaries.yaml` pipeline:

1. Updates `Cargo.toml` version from the tag, regenerates `Cargo.lock`
2. Builds binaries, uploads each tarball with a `.sha256` file to S3 (served as `dl.ricochet.rs`), creates GitHub release
3. Bumps version in `install.sh` and `install.ps1`, commits and pushes to main
4. Triggers the `homebrew-tap` repo's `update-formula` workflow

The release workflows skip a tag on a `chore: bump version to` commit, so restart the original tag pipeline to retry a failed release instead of tagging the bump commit again.

### Development Notes

- Git hooks use **prek** (`prek.toml`), not pre-commit; hooks should mirror the checks in `.crow/lint.yaml`
- Run `cargo check --all-targets` before committing so compile errors are caught locally, not in CI
- Place new integration tests as submodules under `tests/integration/` (stateless HTTP), `tests/env_tests/` (env or CWD mutations, holding `ENV_LOCK`), `tests/cli/` (CLI subprocesses), or `tests/json_output_test.rs` instead of adding top-level `tests/*.rs` binaries
- mockito answers with the first matching mock that has not reached its expected hits (one by default), then with the last matching one, so a test needing a different response from an endpoint `mock_api` already serves must create its mocks on its own server before calling `mock_api` on it and point the CLI there with `Cli::use_server` (or use `Cli::isolated()` when modifying the default server)
- Run tests with `cargo test --all-features --workspace`
- The project uses tokio for async runtime
- HTTP client uses reqwest with 5-minute timeout
- Use `http_client_builder()` in `src/client.rs` to create a reqwest client
- File uploads support both individual files and directory bundling (creates tar.gz)
- Uses ULID for unique identifiers
- `ContentItem::validate_config` resolves a relative entrypoint against the process working directory, so validate a copy whose entrypoint is joined to the project directory or a Shiny directory entrypoint is rejected
- `diagnose` in `src/commands/lsp.rs` matches each `ContentError` variant to its `_ricochet.toml` key path, so give a new variant its own path rather than a catch-all arm, or the editor shows its diagnostic on line 0
- Spawn the CLI from a `ricochet mcp` tool instead of calling a command function that prints, or you write into the MCP channel on stdout
- Validate input with the `ricochet-core` type the server parses it with, such as `CronSchedule`, rather than a local parser, or the CLI accepts values the server rejects with a 400
- The CLI ships independently of the server; a new API query parameter is silently ignored by servers that predate it, so detect support from a field in the response rather than assuming the request was honored
- Keep the Linux and Windows tarballs on the GitHub release, because `ricochet self update` in CLI 1.6.1 and earlier downloads them from there
- Exercise `install.ps1` in the `mcr.microsoft.com/powershell` container with `PROCESSOR_ARCHITECTURE` and `RICOCHET_INSTALL_DIR` set; the registry and PATH writes are unavailable on Linux, so that run covers only the fallback branch
- Exercise the `install.sh` Windows branch by putting a `uname` stub that reports `MINGW64_NT-10.0` ahead of the real one on `PATH`
