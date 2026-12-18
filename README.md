# commit-message

A terminal CLI that generates a git commit message from your changes with GitHub Copilot — the same way VS Code's **Generate Commit Message** sparkle button works.

It reads your staged changes (or all changes if nothing is staged), sends the diff together with your repository's recent commit style to Copilot, and prints a commit message to stdout.

```sh
$ git add -p
$ commit-message
feat: validate name input in greet function
```

## How it mirrors VS Code

| VS Code | `commit-message` |
| --- | --- |
| Uses only staged changes when anything is staged | Same (override with `--staged` or `--all`) |
| Falls back to working tree + untracked files | Same |
| Sends repo name, branch, last 5 repo commit subjects, last 5 commit subjects by your git user | Same |
| Sends per-file diffs, truncated at 100k chars | Same (`maxDiffChars` in config) |
| Skips binary files and untracked files over 1 MB | Same |
| Uses `copilot-fast` (`gpt-4o-mini`) with low temperature | Same default (`--model`, `--temperature`) |
| Asks for a single ```` ```text ```` block and extracts it | Same |
| Places the result in the message box for you to edit | Prints it to stdout for you to review |
| Uses VS Code's custom instructions setting | Uses `--instructions` or `.commit-message.json` |

## Install

Requirements: Git and Rust 1.85+ (edition 2024).

```sh
cargo install --path .
# or build without installing:
cargo build --release
# binary: target/release/commit-message
```

Optionally add a git alias:

```sh
git config --global alias.cm '!commit-message'
# then: git cm
```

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
commit-message

# Only staged changes; error if nothing is staged
commit-message --staged

# Everything: staged + unstaged + untracked
commit-message --all

# Add your own instruction
commit-message --instructions "Use imperative mood and mention the user impact"

# Enforce Conventional Commits
commit-message --conventional

# See exactly what would be sent, without calling Copilot
commit-message --print-prompt

# Use another model
commit-message --model gpt-4.1

# List models available to your Copilot account
commit-message --list-models

# Diagnostics on stderr
commit-message --verbose
```

### Options

| Option | Description |
| --- | --- |
| `-s, --staged` | Only use staged changes |
| `-a, --all` | Use staged, unstaged, and untracked changes |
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

The generated message is printed to stdout with nothing else, so it can be piped:

```sh
msg=$(commit-message)
git commit -m "$msg"
```

## Configuration

Global config: `$XDG_CONFIG_HOME/commit-message/config.json` (or `~/.config/commit-message/config.json`).  
Project config: `.commit-message.json` in the repository root.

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

Precedence: CLI flags > project config > global config > defaults. Scalar values are overridden; `instructions` are appended in order (global, project, CLI).

The diff and context limits are also reduced automatically when the selected model reports a smaller prompt-token limit (the CLI reads `max_prompt_tokens` from Copilot's `/models` endpoint and retries with a smaller budget if a request still exceeds it). If a model rejects `temperature` (some newer reasoning models do), the CLI retries without it.

## How it works

1. Finds the repository root and branch with `git`.
2. Chooses changes: staged-only if anything is staged, otherwise working-tree changes (`git diff HEAD`) plus untracked files. With no commits yet, it uses `git diff --cached` and `git diff`.
3. Builds the diff:
   - each file section is capped at `maxDiffChars` (default 100k characters)
   - total output is capped at `maxTotalChars` (default 200k characters)
   - the total budget is shared fairly across files so a large file early in the diff cannot starve the rest
   - untracked files become synthetic `new file` patches; binary files and files over 1 MB are skipped
4. Collects the last 5 repository commit subjects and the last 5 subjects by `git config user.name`.
5. Adds current-file context (numbered lines) for modified files: index content for staged-only diffs, working-tree content for `--all`/unstaged diffs. Capped at `maxContextChars` (default 100k characters); text beyond the cap is marked `[context truncated]`.
6. Fits the prompt within the model's prompt-token limit (for example, `gpt-4o-mini` allows 12,288 prompt tokens on some Copilot plans, so the 200k-character default is reduced to roughly 19k diff characters plus 6k context characters).
7. Sends the VS Code prompt to Copilot Chat (`gpt-4o-mini`, temperature 0.1, max 400 tokens, non-streaming).
8. Extracts the single ```` ```text ```` block (or the raw response) and prints it.

## Limitations

- The Copilot endpoint is unofficial and requires an active Copilot subscription.
- Context summarization is simpler than VS Code's prompt renderer: files are added in path order up to the context cap rather than token-budgeted individually.
- The VS Code setting `github.copilot.chat.commitMessageGeneration.instructions` is not read; use the config file or `--instructions`.
- The tool only generates and prints the message — it never stages or commits anything.
- Very large diffs or files are truncated; check `--print-prompt` if a message seems to miss a change. On plans where `gpt-4o-mini` has a 12k-token prompt limit, a very large initial commit is summarized from truncated sections rather than every line; use `--model` with a larger-context model (see `--list-models`) if needed.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The test suite is offline. Integration tests create temporary git repositories and use `--print-prompt`, so they never call the Copilot API.

To try the real request without committing anything in a repository:

```sh
cargo run -- --print-prompt
cargo run -- --verbose
```

## License

MIT
