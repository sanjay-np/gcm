use std::io::{self, IsTerminal, Write};

use anyhow::{Context, Result, bail};

use super::INSTALL;

// Non-interactive callers may still have a native OAuth client configured.
pub(super) fn offer() -> Result<bool> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Ok(false);
    }

    #[cfg(unix)]
    let plan = format!("from GitHub to {}", destination()?.display());
    #[cfg(windows)]
    let plan = "using WinGet";

    eprint!("GitHub Copilot CLI was not found. Install it {plan}? [y/N] ");
    io::stderr().flush()?;
    if !confirmed(io::stdin().lock())? {
        bail!("Installation cancelled. No changes made.");
    }

    #[cfg(unix)]
    download().context("could not install Copilot CLI")?;
    #[cfg(windows)]
    if !std::process::Command::new("winget")
        .args(["install", "--id", "GitHub.Copilot", "--exact"])
        .status()
        .context(INSTALL)?
        .success()
    {
        bail!("WinGet could not install Copilot CLI. {INSTALL}");
    }
    Ok(true)
}

fn confirmed(mut input: impl io::BufRead) -> io::Result<bool> {
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

#[cfg(unix)]
pub(super) fn destination() -> Result<std::path::PathBuf> {
    let home = dirs::home_dir()
        .filter(|dir| dir.is_absolute())
        .context("cannot find home directory")?;
    Ok(home.join(".local/bin/copilot"))
}

#[cfg(unix)]
fn asset() -> Result<String> {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        "linux" if cfg!(target_env = "musl") => "linuxmusl",
        "linux" => "linux",
        _ => bail!(INSTALL),
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => bail!(INSTALL),
    };
    Ok(format!("copilot-{os}-{arch}.tar.gz"))
}

#[cfg(unix)]
fn download() -> Result<()> {
    use std::time::Duration;

    const BASE: &str = "https://github.com/github/copilot-cli/releases/latest/download";
    let target = destination()?;
    if target.symlink_metadata().is_ok() {
        bail!(
            "{} already exists. Check its permissions and PATH",
            target.display()
        );
    }
    let name = asset()?;
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .user_agent("gcm")
        .timeout(Duration::from_secs(300))
        .build()?;
    let get = |file: &str| {
        client
            .get(format!("{BASE}/{file}"))
            .send()?
            .error_for_status()
    };

    eprintln!("Downloading GitHub Copilot CLI…");
    let sums = get("SHA256SUMS.txt")?.text()?;
    let archive = verify_download(get(&name)?, &name, &sums)?;
    unpack(archive, &target)
}

#[cfg(unix)]
fn verify_download(mut response: impl io::Read, name: &str, sums: &str) -> Result<std::fs::File> {
    use std::io::Seek;

    let mut archive = tempfile::tempfile()?;
    let mut hash = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut buffer = [0u8; 64 * 1024];
    const MIB: u64 = 1024 * 1024;
    let mut downloaded = 0u64;
    loop {
        let count = response.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        archive.write_all(&buffer[..count])?;
        hash.update(&buffer[..count]);
        let previous = downloaded;
        downloaded += count as u64;
        if downloaded / MIB != previous / MIB {
            eprint!("\rDownloaded {} MiB", downloaded / MIB);
        }
    }
    if downloaded >= MIB {
        eprintln!();
    }
    let checksum = hash
        .finish()
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    if !sums
        .lines()
        .any(|line| line.split_whitespace().eq([checksum.as_str(), name]))
    {
        bail!("GitHub Copilot CLI checksum mismatch. Download discarded");
    }
    archive.rewind()?;
    Ok(archive)
}

#[cfg(unix)]
fn unpack(archive: std::fs::File, target: &std::path::Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    let bin = target.parent().context("invalid install directory")?;
    std::fs::create_dir_all(bin)?;
    let file = tempfile::NamedTempFile::new_in(bin)?;
    // Extract only the executable to a new file. Archive paths never control
    // the destination, and an existing installation cannot be overwritten.
    let status = Command::new("tar")
        .current_dir(bin)
        .args(["-xzOf", "-", "copilot"])
        .env_remove("TAR_OPTIONS")
        .stdin(archive)
        .stdout(file.as_file().try_clone()?)
        .status()
        .context("could not run tar to unpack Copilot CLI")?;
    if !status.success() || file.as_file().metadata()?.len() == 0 {
        bail!("could not extract the Copilot CLI executable");
    }
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o755))?;
    file.persist_noclobber(target)
        .with_context(|| format!("cannot install to {}", target.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_needs_explicit_consent() {
        for answer in ["", "\n", "no\n", "n\n", "yeah\n", "yes please\n", "n\ny\n"] {
            assert!(!confirmed(answer.as_bytes()).unwrap());
        }
        for answer in ["Y\n", "yes\n", "  YES  \r\n"] {
            assert!(confirmed(answer.as_bytes()).unwrap());
        }
    }

    #[cfg(unix)]
    #[test]
    fn checksum_must_match_the_download_and_the_platform() {
        use std::io::Read;
        let sums =
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  sample.tar.gz\n";
        assert!(verify_download(&b"abc"[..], "other.tar.gz", sums).is_err());
        assert!(verify_download(&b"bad"[..], "sample.tar.gz", sums).is_err());
        let mut archive = verify_download(&b"abc"[..], "sample.tar.gz", sums).unwrap();
        let mut content = Vec::new();
        archive.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"abc");
    }

    #[cfg(unix)]
    #[test]
    fn installs_only_the_executable_and_never_overwrites_existing_files() {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("copilot"), b"mock").unwrap();
        std::fs::write(root.join("extra"), b"unused").unwrap();
        let archive = root.join("test.tar.gz");
        assert!(
            Command::new("tar")
                .current_dir(root)
                .args(["-czf", "test.tar.gz", "copilot", "extra"])
                .status()
                .unwrap()
                .success()
        );
        let target = root.join("bin/copilot");
        unpack(std::fs::File::open(&archive).unwrap(), &target).unwrap();
        assert_ne!(target.metadata().unwrap().permissions().mode() & 0o111, 0);
        assert_eq!(std::fs::read(&target).unwrap(), b"mock");
        assert!(!root.join("bin/extra").exists());
        std::fs::write(&target, b"existing").unwrap();
        assert!(unpack(std::fs::File::open(archive).unwrap(), &target).is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"existing");
    }
}
