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

Run these commands on each computer. You don't need the Copilot CLI.

```sh
gcm login        # Follow the sign-in instructions
gcm auth status  # Check the active account, credential source and Copilot access
```

If you're signed in only in an editor, `gcm` may need a separate login. Run `gcm login --with-token` and paste a [fine-grained token](https://github.com/settings/personal-access-tokens/new?name=gcm&copilot_requests=write) with **Copilot Requests** set to **Read and write**. The prompt hides your input. `gcm` verifies access before saving the token in your system keyring.

`gcm` checks `COPILOT_GITHUB_TOKEN`, `GITHUB_TOKEN` and `GH_TOKEN` first, then its saved login, the GitHub CLI and `~/.config/github-copilot/`. Run `gcm logout` to clear the local login and cache and stop automatic sign-in. Other apps stay signed in. Environment variables still take priority until you unset them.

To enable [browser sign-in](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#device-flow), set `GCM_GITHUB_CLIENT_ID` to a GitHub OAuth app's public client ID with device flow enabled. Without it, `gcm login` reuses an existing credential or prompts for a token.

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
