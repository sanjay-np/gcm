// Authentication is global. Never read tokens or OAuth settings from a checkout.
mod device;

use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use keyring::Entry;

use crate::{
    cache::Cache,
    config,
    copilot::{self, CopilotClient},
    print_output,
};

const SAVED: &str = "gcm system keyring";
const NO_LOGIN: &str = "Not signed in. Run `gcm login`.";
const TOKEN_URL: &str =
    "https://github.com/settings/personal-access-tokens/new?name=gcm&copilot_requests=write";
const KEYRING_ERROR: &str =
    "Cannot access the system keyring. Unlock it or set COPILOT_GITHUB_TOKEN for this shell";

// An explicit logout disables automatic discovery, so the next request cannot
// silently switch from a gcm login to another account in gh or an editor.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Automatic,
    Saved,
    SignedOut,
}

fn state_path() -> Result<PathBuf> {
    Ok(config::global_config_dir()
        .context("cannot find user configuration directory")?
        .join("gcm")
        .join("auth-state"))
}

fn mode(path: &Path) -> Result<Mode> {
    match fs::read_to_string(path) {
        Ok(value) => match value.trim() {
            "keyring" => Ok(Mode::Saved),
            "signed-out" => Ok(Mode::SignedOut),
            _ => bail!("unrecognized gcm login state at {}", path.display()),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Mode::Automatic),
        Err(e) => Err(e).context("cannot read gcm login state"),
    }
}

fn write_mode(path: &Path, mode: Mode) -> Result<()> {
    let dir = path.parent().context("invalid login state path")?;
    let value = match mode {
        Mode::Saved => "keyring",
        Mode::SignedOut => "signed-out",
        Mode::Automatic => {
            if let Err(err) = fs::remove_file(path)
                && err.kind() != io::ErrorKind::NotFound
            {
                return Err(err.into());
            }
            return Ok(());
        }
    };
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(file, "{value}")?;
    file.persist(path).context("cannot save gcm login state")?;
    Ok(())
}

fn entry() -> Result<Entry> {
    Entry::new("io.github.sanjay-np.gcm", "github.com").context(KEYRING_ERROR)
}

fn environment() -> Option<(String, String)> {
    ["COPILOT_GITHUB_TOKEN", "GITHUB_TOKEN", "GH_TOKEN"]
        .into_iter()
        .find_map(|name| {
            let value = env::var(name).ok()?;
            let token = value.trim();
            (!token.is_empty()).then(|| (token.to_owned(), format!("${name}")))
        })
}

pub fn credentials() -> Result<(String, String)> {
    if let Some(credential) = environment() {
        return Ok(credential);
    }
    match mode(&state_path()?)? {
        Mode::SignedOut => bail!(NO_LOGIN),
        Mode::Saved => Ok((read_saved(&entry()?)?, SAVED.into())),
        Mode::Automatic => copilot::external_credentials()?.context(NO_LOGIN),
    }
}

fn read_saved(key: &Entry) -> Result<String> {
    match key.get_password() {
        Ok(value) => Ok(value),
        Err(keyring::Error::NoEntry) => bail!("No saved credential found. Run `gcm login` again."),
        Err(_) => bail!(KEYRING_ERROR),
    }
}

fn verify(token: &str, source: &str) -> Result<Option<String>> {
    CopilotClient::verify(token)
        .with_context(|| format!("could not verify Copilot access using {source}"))
}

fn report(account: Option<String>, source: &str) -> Result<()> {
    let who = match account {
        Some(user) => format!(" as @{user}"),
        None => String::new(),
    };
    print_output(&format!(
        "Signed in{who} via {source}. Copilot access verified."
    ))
}

pub fn status() -> Result<()> {
    let (token, source) = credentials()?;
    report(verify(&token, &source)?, &source)
}

fn token_input(with_token: bool) -> Result<String> {
    let token = if io::stdin().is_terminal() {
        eprintln!(
            "Create a fine-grained token for your personal account with Copilot Requests (write).\n{TOKEN_URL}"
        );
        rpassword::prompt_password("Paste your GitHub token (hidden): ")?
    } else {
        if !with_token {
            bail!(
                "For non-interactive login, pipe a token to `gcm login --with-token` or set COPILOT_GITHUB_TOKEN"
            );
        }
        let mut buffer = String::new();
        io::stdin()
            .take(16385)
            .read_to_string(&mut buffer)
            .context("cannot read token from stdin")?;
        buffer
    };
    let value = token.trim();
    if value.is_empty() || token.len() > 16384 || !value.bytes().all(|b| b.is_ascii_graphic()) {
        bail!("expected one non-empty GitHub token");
    }
    Ok(value.to_owned())
}

fn save(
    path: &Path,
    key: &Entry,
    token: &str,
    verify: impl FnOnce(&str) -> Result<Option<String>>,
) -> Result<Option<String>> {
    let previous = mode(path)?;
    let account = verify(token)?;
    key.set_password(token)
        .map_err(|_| anyhow::anyhow!(KEYRING_ERROR))?;
    if previous != Mode::Saved
        && let Err(err) = write_mode(path, Mode::Saved)
    {
        let _ = key.delete_credential();
        return Err(err);
    }
    Ok(account)
}

pub fn login(with_token: bool) -> Result<()> {
    let path = state_path()?;
    let id = device::client_id();
    if !with_token {
        if let Some((token, source)) = environment() {
            return report(verify(&token, &source)?, &source);
        }
        // Reuse a working sign-in without copying another program's token.
        let previous = mode(&path)?;
        let existing = if id.is_some() {
            None
        } else if previous == Mode::Saved {
            match read_saved(&entry()?) {
                Ok(token) => Some((token, SAVED.into())),
                Err(err) if io::stdin().is_terminal() => {
                    eprintln!("{err:#}");
                    None
                }
                Err(err) => return Err(err),
            }
        } else {
            copilot::external_credentials()?
        };
        if let Some((token, source)) = existing {
            match verify(&token, &source) {
                Ok(account) => {
                    if previous == Mode::SignedOut {
                        write_mode(&path, Mode::Automatic)?;
                    }
                    return report(account, &source);
                }
                Err(err) if io::stdin().is_terminal() => eprintln!("{err:#}"),
                Err(err) => return Err(err),
            }
        }
    }
    let token = match id {
        Some(id) if !with_token => device::authorize(&id)?,
        _ => token_input(with_token)?,
    };
    let account = save(&path, &entry()?, &token, |token| {
        verify(token, "the supplied credential")
    })?;
    if let Some((_, source)) = environment() {
        eprintln!("Saved the login. {source} still takes priority until you unset it.");
    }
    report(account, SAVED)
}

fn sign_out(path: &Path, key: Option<&Entry>) -> Result<()> {
    if let Some(key) = key {
        match key.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {}
            Err(_) => bail!("cannot remove gcm's login. Unlock the system keyring and try again"),
        }
    }
    write_mode(path, Mode::SignedOut)
}

pub fn logout() -> Result<()> {
    let path = state_path()?;
    let key = (mode(&path)? == Mode::Saved).then(entry).transpose()?;
    sign_out(&path, key.as_ref())?;
    Cache::clear().context("signed out, but could not clear the gcm cache")?;
    if let Some((_, source)) = environment() {
        eprintln!("{source} is still set. Unset it to stop using that credential.");
    }
    print_output("Signed out of gcm locally. Other applications are unchanged.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use keyring::mock::MockCredential;

    #[test]
    fn validated_login_replaces_only_the_gcm_entry_and_logout_disables_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gcm/auth-state");
        let key = Entry::new_with_credential(Box::new(MockCredential::default()));
        assert!(mode(&path).unwrap() == Mode::Automatic);
        save(&path, &key, "first", |_| Ok(Some("user".into()))).unwrap();
        assert!(mode(&path).unwrap() == Mode::Saved);
        assert_eq!(fs::read_to_string(&path).unwrap(), "keyring\n");
        assert_eq!(read_saved(&key).unwrap(), "first");

        // Keep the existing credential if the new account lacks Copilot access.
        let failed = save(&path, &key, "second", |_| bail!("denied"));
        assert!(failed.is_err());
        assert_eq!(read_saved(&key).unwrap(), "first");
        save(&path, &key, "third", |_| Ok(None)).unwrap();
        assert_eq!(read_saved(&key).unwrap(), "third");

        sign_out(&path, Some(&key)).unwrap();
        assert!(mode(&path).unwrap() == Mode::SignedOut);
        assert!(matches!(key.get_password(), Err(keyring::Error::NoEntry)));
        sign_out(&path, None).unwrap();
        write_mode(&path, Mode::Automatic).unwrap();
        assert!(mode(&path).unwrap() == Mode::Automatic);
    }

    #[test]
    fn unavailable_keyring_does_not_create_a_plaintext_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth-state");
        let key = Entry::new_with_credential(Box::new(MockCredential::default()));
        key.get_credential()
            .downcast_ref::<MockCredential>()
            .unwrap()
            .set_error(keyring::Error::Invalid("mock".into(), "unavailable".into()));
        let err = save(&path, &key, "private-value", |_| Ok(None)).unwrap_err();
        assert!(!format!("{err:#}").contains("private-value"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
