# gcm

Generate Git commit messages from your changes with GitHub Copilot. By default, `gcm` prints a suggestion for review. It never stages or pushes files.

```text
fix(auth): handle expired sessions

- Redirected users to sign in again when their session expired.
- Added a regression test for expired sessions.
```

## Install

You need Git and an active GitHub Copilot plan.

On macOS or Linux (glibc), use the [installer](install.sh) for ARM64 or x86_64. It requires `curl` and either `sha256sum` or `shasum`.

```sh
curl -fsSL https://github.com/sanjay-np/gcm/releases/latest/download/install.sh | sh
```

If your shell can't find `gcm`, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile and reopen the terminal. If `gcm` is already a shell alias, use `command gcm`.

To install from this repository with Rust 1.88 or later, run `cargo install --locked --path .`.

## Sign in

Run `gcm login` in a terminal. If [GitHub Copilot CLI](https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli) is missing, type **y** to install it and continue signing in. Press **Enter** to cancel. On macOS and Linux, gcm verifies the download and installs it at `~/.local/bin/copilot`.

```sh
gcm login        # Approve the sign-in in your browser
gcm auth status  # Check the active account and Copilot access
```

Over SSH or if the browser doesn't open, run `gcm login --device-code` and enter the one-time code on GitHub. You don't need GitHub CLI (`gh`) or a personal token.

Copilot CLI manages your session and selects a model automatically. Use `gcm models` to see the choices and `--model` to pick one. Run `gcm logout` to disconnect gcm while keeping Copilot CLI signed in.

For automation, `COPILOT_GITHUB_TOKEN`, `GITHUB_TOKEN` and `GH_TOKEN` override your login, even after logout. Unset them if `gcm auth status` shows the wrong account. Direct API access also supports `gcm login --with-token`, `--temperature` and `--max-tokens`.

## Generate your first message

In a Git repository, choose the changes you want to commit.

```sh
git add -p              # Stage selected edits
gcm --staged --preview  # Check which files are included, offline
gcm --staged            # Generate and print a message
```

Plain `gcm` uses staged changes first. **If nothing is staged, it includes unstaged changes and untracked files.** Use `--staged` to prevent that fallback.

## Review and commit

| Command | What it does |
| --- | --- |
| `gcm -I` | Review a message for staged changes before committing |
| `gcm -c` | Commit all staged changes immediately, without review |
| `gcm --copy` | Copy the suggestion to your clipboard and print it |
| `gcm --amend` | Suggest a new message for the last commit |

In interactive mode (`-I`), press **Enter** to commit, or type `e` to edit, `r` to regenerate, `c` to copy, or `q` to cancel, then press Enter.

Use `gcm --amend -I` to review and replace the last commit message. Confirming rewrites Git history and leaves staged changes pending.

## Customize the message

The default format is a Conventional Commit subject followed by a bulleted summary.

```sh
gcm --short                 # Subject only
gcm --type fix --scope auth # Start with fix(auth)
gcm --detailed              # Explain why the changes matter
gcm -i "Focus on user-facing changes"
```

Run `gcm init` to create a project-level `.gcm.json` and `gcm config` to see the active settings. Use `gcm --help` for all options.

## What Copilot receives

The prompt includes the selected diff, file context, repository name, branch, recent commit subjects and custom instructions. Run `gcm --print-prompt` to inspect it offline. Automatic secret detection can miss sensitive data.

Use `--exclude '*.log'` for one run or add Git ignore patterns to `.gcmignore` at the repository root. **Exclusions only affect the prompt.** Unstage any files you want to keep out of the commit.

## Update or uninstall

Run `gcm update` to update or `gcm uninstall` to remove the CLI. Both keep your configuration.

## License

[MIT](LICENSE)
