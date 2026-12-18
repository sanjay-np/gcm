# gcm

A terminal CLI that generates a git commit message from your changes with GitHub Copilot — the same way VS Code's **Generate Commit Message** sparkle button works.

By default, `gcm` sends staged changes and recent commit subjects to Copilot and prints a suggested message. If nothing is staged, it uses working-tree changes and untracked files. Use `gcm --autocommit` to commit staged changes immediately.

```sh
$ git add -p
$ gcm
feat: validate name input in greet function
```

## How it mirrors VS Code

| VS Code | `gcm` |
| --- | --- |
| Uses only staged changes when anything is staged | Same (override with `--staged` or `--all`) |
| Falls back to working tree + untracked files | Same |
| Sends repo name, branch, last 5 repo commit subjects, last 5 commit subjects by your git user | Same |
| Sends per-file diffs, truncated at 100k chars | Same (`maxDiffChars` in config) |
| Skips binary files and untracked files over 1 MB | Same |
| Uses `copilot-fast` (`gpt-4o-mini`) with low temperature | Same default (`--model`, `--temperature`) |
| Asks for a single ```` ```text ```` block and extracts it | Same |
| Places the result in the message box for you to edit | Prints it to stdout for you to review |
| Uses VS Code's custom instructions setting | Uses `--instructions` or `.gcm.json` |

## Install

### macOS and Linux

Install the latest [GitHub release](https://github.com/sanjay-np/gcm/releases/latest) on x86_64 or ARM64. You need Git, curl, and either `sha256sum` or `shasum`. The Linux binaries target glibc systems such as Ubuntu 22.04 and newer.

```sh
curl -fsSL https://github.com/sanjay-np/gcm/releases/latest/download/install.sh | sh
```

The [installer](install.sh) verifies the binary against the release's SHA-256 checksums, runs `gcm --version`, and installs it in `~/.local/bin`. If needed, add the following line to your shell profile and open a new terminal.

```sh
export PATH="$HOME/.local/bin:$PATH"
```

For another location, replace `| sh` with `| GCM_INSTALL_DIR="/absolute/path/to/bin" sh`. Run `gcm --help` to check the installation. If your shell defines a `gcm` alias, use `command gcm --help` to bypass it.

### Build from source

With Git and Rust 1.88 or newer, run these commands in the checkout.

```sh
cargo install --locked --path .
# To build without installing, use the binary at target/release/gcm
cargo build --release --locked
```

### Update or uninstall

```sh
gcm update
gcm uninstall
```

Both commands work outside a Git repository. They manage the installation you invoke and keep your configuration, credentials, and source files.

- **Release install** — `gcm update` downloads and verifies the latest binary in the same directory. `gcm uninstall` removes that binary and its `.gcm-release` marker.
- **Cargo install** — `gcm update` uses the original source directory recorded by Cargo. When the current branch tracks an upstream, it runs `git pull --ff-only` before rebuilding. Use `gcm update --local` to skip the pull. If you moved the checkout, run `cargo install --locked --path .` there. `gcm uninstall` uses Cargo to remove the installed binary.

## Authentication

## Authentication

The CLI looks for GitHub credentials in this order:

1. `COPILOT_GITHUB_TOKEN`
2. `GITHUB_TOKEN`
3. `GH_TOKEN`
4. `gh auth token` (when the GitHub CLI is installed)
5. `~/.config/github-copilot/apps.json`, then `hosts.json` (written by the Copilot CLI / Copilot Neovim plugin)

It exchanges the GitHub token for a short-lived Copilot token at `https://api.github.com/copilot_internal/v2/token`, then uses the API endpoint GitHub returns. Your Copilot plan must be active. Tokens are never logged.

If no credentials are found:

```sh
copilot          # sign in with the GitHub Copilot CLI
# or
export GITHUB_TOKEN=...
```

> **Note:** this uses Copilot's internal API — the same endpoints Copilot Chat uses. It is not an officially documented public API and may change. The CLI does not read VS Code's Keychain-stored token.

## Usage

```sh
# Default: staged changes if any, otherwise tracked + untracked changes
gcm

# Only staged changes; error if nothing is staged
gcm --staged

# Generate a message and commit the staged changes immediately
gcm --autocommit

# Everything: staged + unstaged + untracked
gcm --all

# Add your own instruction
gcm --instructions "Use imperative mood and mention the user impact"

# Enforce Conventional Commits
gcm --conventional

# Preview the prompt before model-specific limits, without calling Copilot
gcm --print-prompt

# Use another model
gcm --model gpt-4.1

# List models available to your Copilot account
gcm --list-models

# Diagnostics on stderr
gcm --verbose
```

### Autocommit

Stage the changes you want to commit, then run `gcm -c`.

```sh
git add -p
gcm -c --conventional
```

`-c`, `--autocommit`, and `--auto-commit` all generate a message and run `git commit` without a review prompt. Git hooks and signing settings still apply. The generated message prints after a successful commit. The command never stages or pushes files.

With nothing staged, autocommit exits before contacting Copilot. It also stops if generation fails, the message is empty, or the branch, HEAD, or staged tree has changed when checked before committing. Autocommit cannot be combined with `--all`, `--print-prompt`, or `--list-models`. Use `gcm --staged --print-prompt` to inspect the staged input offline.

### Options

| Option | Description |
| --- | --- |
| `-s, --staged` | Only use staged changes |
| `-a, --all` | Use staged, unstaged, and untracked changes |
| `-c, --autocommit` | Generate a message and immediately commit staged changes |
| `--repo <PATH>` | Run against a repository at `PATH` |
| `-m, --model <MODEL>` | Copilot model (default `gpt-4o-mini`) |
| `-t, --temperature <FLOAT>` | Sampling temperature, 0.0–2.0 (default `0.1`) |
| `--max-tokens <N>` | Maximum completion tokens (default `400`) |
| `-i, --instructions <TEXT>` | Extra instruction; repeatable |
| `--conventional` | Force Conventional Commits style |
| `--no-context` | Omit current-file context from the prompt |
| `--print-prompt` | Print the system and user prompt, then exit |
| `--list-models` | Print available Copilot model IDs, then exit |
| `-v, --verbose` | Print diagnostics to stderr |
| `-h, --help` | Show help |
| `-V, --version` | Show version |

To review the message in your Git editor before committing, run the following command.

```sh
msg=$(gcm --staged) && git commit --edit -m "$msg"
```

## Configuration

Global settings live in `$XDG_CONFIG_HOME/gcm/config.json` or `~/.config/gcm/config.json`. Place project settings in `.gcm.json` at the repository root.

Existing `commit-message/config.json` and `.commit-message.json` files still work when the corresponding new file is absent. The CLI skips symlinked project config files. Autocommit is available only as a command-line flag.

```json
{
  "model": "gpt-4o-mini",
  "temperature": 0.1,
  "maxTokens": 400,
  "maxDiffChars": 100000,
  "maxTotalChars": 200000,
  "maxContextChars": 100000,
  "includeContext": true,
  "conventional": false,
  "instructions": ["Use Conventional Commits", "Mention user-facing changes"]
}
```

CLI flags take precedence over project settings, global settings, and defaults, in that order. Instructions accumulate in global, project, then CLI order.

The diff and context limits are also reduced automatically when the selected model reports a smaller prompt-token limit (the CLI reads `max_prompt_tokens` from Copilot's `/models` endpoint and retries with a smaller budget if a request still exceeds it). If a model rejects `temperature` (some newer reasoning models do), the CLI retries without it.

## How it works

1. Finds the repository root and branch with `git`.
2. Chooses changes: staged-only if anything is staged, otherwise working-tree changes (`git diff HEAD`) plus untracked files. With no commits yet, it uses `git diff --cached` and `git diff`.
3. Builds the diff:
   - each file section is capped at `maxDiffChars` (default 100k characters)
   - total output is capped at `maxTotalChars` (default 200k characters)
   - the total budget is shared fairly across files so a large file early in the diff cannot starve the rest
   - untracked regular files become synthetic `new file` patches. Binary files and files over 1 MB get a summary. The CLI skips untracked symlinks and does not read link targets for context.
4. Collects the last 5 repository commit subjects and the last 5 subjects by `git config user.name`.
5. Adds current-file context (numbered lines) for modified files: index content for staged-only diffs, working-tree content for `--all`/unstaged diffs. The `maxContextChars` cap (default 100k characters) includes line numbers, tags, and truncation markers. A block is omitted if its framing and marker cannot fit.
6. Fits the prompt within the model's prompt-token limit (for example, `gpt-4o-mini` allows 12,288 prompt tokens on some Copilot plans, so the 200k-character default is reduced to roughly 19k diff characters plus 6k context characters).
7. Sends the VS Code prompt to Copilot Chat (`gpt-4o-mini`, temperature 0.1, max 400 tokens, non-streaming).
8. Extracts the single ```` ```text ```` block (or the raw response) and prints it.

## Limitations

- The Copilot endpoint is unofficial and requires an active Copilot subscription.
- Context summarization is simpler than VS Code's prompt renderer: files are added in path order up to the context cap rather than token-budgeted individually.
- The VS Code setting `github.copilot.chat.commitMessageGeneration.instructions` is not read; use the config file or `--instructions`.
- Review untracked files before sending a prompt. Use `--staged` to restrict the diff and file context to staged changes.
- Very large diffs or files are truncated; check `--print-prompt` if a message seems to miss a change. On plans where `gpt-4o-mini` has a 12k-token prompt limit, a very large initial commit is summarized from truncated sections rather than every line; use `--model` with a larger-context model (see `--list-models`) if needed.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The test suite runs offline. Tests use temporary Git repositories, preview prompts locally, and exercise autocommit with stand-in messages.

To try the real request without committing anything in a repository:

```sh
cargo run -- --print-prompt
cargo run -- --verbose
```

## Automatic releases

Each push to `master` starts the [release workflow](.github/workflows/release.yml). GitHub Actions queues pushes and publishes a release after the checks, native builds, and installer tests succeed. Each release includes four binaries for macOS and Linux, `SHA256SUMS`, and `install.sh`.

The first release uses the package version in `Cargo.toml`. Subsequent pushes increment the highest stable version tag by one patch, so `v0.1.0` becomes `v0.1.1`. To start a new minor or major version, raise the package version above the latest tag and refresh `Cargo.lock` with `cargo check` before pushing.

Released binaries report the selected version with `gcm --version`. Local Cargo builds use the package version. The workflow leaves the source branch unchanged.

You can retry a failed run from **Actions → Release**. Manual runs and explicit `vMAJOR.MINOR.PATCH` tags are also supported. The workflow reuses an existing tag for the same commit and skips publication if that tag already has a release.

## License

MIT
