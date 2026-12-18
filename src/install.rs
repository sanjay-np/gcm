use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};
use reqwest::Url;
use serde_json::Value;

use crate::cli;

pub fn check() -> Result<()> {
    let latest: Value = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("gcm")
        .build()?
        .get("https://api.github.com/repos/sanjay-np/gcm/releases/latest")
        .send()?
        .error_for_status()?
        .json()?;
    let tag = latest["tag_name"].as_str().context("release missing tag")?;
    let current = semver::Version::parse(cli::VERSION.trim_start_matches('v'))?;
    let available = semver::Version::parse(tag.trim_start_matches('v'))?;
    if available > current {
        println!("gcm {available} available (installed {current}). Run `gcm update` to install.");
    } else {
        println!("gcm {current} is up to date (latest release {available}).");
    }
    Ok(())
}

pub fn run(update_local: Option<bool>) -> Result<()> {
    // Target the running executable, even with a custom Cargo install root.
    let exe = env::current_exe()?.canonicalize()?;
    let dir = exe.parent().context("missing installation directory")?;
    let marker = dir.join(".gcm-release");
    if exe.file_name().is_some_and(|name| name == "gcm")
        && fs::read_to_string(&marker).is_ok_and(|id| id.trim() == "sanjay-np/gcm")
    {
        match update_local {
            Some(true) => bail!("--local only applies to Cargo installs"),
            Some(false) => {
                let status = Command::new("sh")
                    .args(["-c", include_str!("../install.sh")])
                    .env("GCM_INSTALL_DIR", dir)
                    .status()
                    .context("failed to run the release installer")?;
                if !status.success() {
                    bail!("release update failed ({status})");
                }
            }
            None => {
                fs::remove_file(&exe)
                    .with_context(|| format!("failed to remove {}", exe.display()))?;
                fs::remove_file(marker).context("failed to remove the release marker")?;
                eprintln!("Removed {}", exe.display());
            }
        }
        return Ok(());
    }

    let root = exe
        .parent()
        .filter(|dir| dir.ends_with("bin"))
        .and_then(Path::parent)
        .context("run the installed gcm binary (cargo install --locked --path .)")?;
    let source = installed_source(root)?;
    let mut cargo = Command::new("cargo");
    cargo.current_dir(root);

    match update_local {
        Some(local) => {
            let path = source
                .strip_prefix("path+")
                .and_then(|url| Url::parse(url).ok())
                .and_then(|url| url.to_file_path().ok())
                .context(
                    "gcm update requires a local installation made with cargo install --path",
                )?;
            if !path.join("Cargo.toml").is_file() {
                bail!(
                    "source checkout missing at {}. Run cargo install --locked --path . from the gcm checkout",
                    path.display()
                );
            }
            if !local && tracks_upstream(&path)? {
                eprintln!("Updating {} from its upstream branch", path.display());
                let status = Command::new("git")
                    .current_dir(&path)
                    .args(["pull", "--ff-only", "--no-rebase"])
                    .status()
                    .context("failed to run git pull")?;
                if !status.success() {
                    bail!("git pull failed. Check the gcm checkout or run gcm update --local");
                }
            }
            eprintln!("Installing gcm from {}", path.display());
            cargo
                .current_dir(&path)
                .args(["install", "--locked", "--path"])
                .arg(&path)
                .args(["--bin", "gcm", "--root"])
                .arg(root)
                .arg("gcm");
        }
        None => {
            cargo
                .args(["uninstall", "--root"])
                .arg(root)
                .args(["--bin", "gcm", "gcm"]);
        }
    }

    let status = cargo
        .status()
        .context("failed to run Cargo. Check that cargo is on PATH")?;
    if !status.success() {
        bail!("Cargo failed ({status})");
    }
    Ok(())
}

fn installed_source(root: &Path) -> Result<String> {
    let data = fs::read(root.join(".crates2.json")).with_context(|| {
        format!(
            "cannot find Cargo installation metadata in {}",
            root.display()
        )
    })?;
    let records: Value =
        serde_json::from_slice(&data).context("invalid Cargo installation metadata")?;
    let installs = records["installs"]
        .as_object()
        .context("missing Cargo install records")?;
    let binary = format!("gcm{}", env::consts::EXE_SUFFIX);
    for (id, record) in installs {
        if id.starts_with("gcm ")
            && record["bins"]
                .as_array()
                .is_some_and(|bins| bins.iter().any(|bin| bin == &binary))
            && let Some((_, source)) = id.split_once(" (")
            && let Some(source) = source.strip_suffix(')')
        {
            return Ok(source.to_owned());
        }
    }
    bail!("Cargo has no record of gcm in {}", root.display())
}

fn tracks_upstream(path: &Path) -> Result<bool> {
    if !path.join(".git").exists() {
        return Ok(false);
    }
    let output = Command::new("git")
        .current_dir(path)
        .args(["rev-parse", "--verify", "--quiet", "@{upstream}"])
        .output()
        .context("failed to check the upstream branch")?;
    Ok(output.status.success())
}
