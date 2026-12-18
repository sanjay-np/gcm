use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::{Cli, git};
use anyhow::{Context, Result, bail};

pub fn status(text: &str) {
    if io::stderr().is_terminal() {
        if std::env::var_os("NO_COLOR").is_none() {
            eprintln!("\x1b[36mgcm\x1b[0m  {text}");
        } else {
            eprintln!("gcm  {text}");
        }
    }
}

pub fn edit(root: &Path, message: &str) -> Result<String> {
    let editor = git::run_git(root, &["var", "GIT_EDITOR"])
        .context("set GIT_EDITOR or configure git core.editor")?;
    let mut file = tempfile::Builder::new().prefix("GCM_EDITMSG-").tempfile()?;
    writeln!(file, "{message}")?;
    // Git editor settings can contain shell arguments. Pass only the temporary
    // path as a positional argument, never interpolate generated text.
    let status = Command::new("sh")
        .current_dir(root)
        .arg("-c")
        .arg(format!("{} \"$1\"", editor.trim()))
        .arg("gcm-editor")
        .arg(file.path())
        .stdout(io::stderr())
        .status()
        .context("could not start the Git editor")?;
    if !status.success() {
        bail!("editor exited with {status}");
    }
    let text = std::fs::read_to_string(file.path())?;
    if text.trim().is_empty() {
        bail!("empty message. Cancelled");
    }
    Ok(text.trim().to_owned())
}

pub fn copy(message: &str) -> Result<()> {
    let tools: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("clip", &[])]
    } else {
        &[
            ("wl-copy", &[]),
            ("xclip", &["-selection", "clipboard"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };
    for (program, args) in tools {
        if let Ok(mut child) = Command::new(program)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
        {
            let result = child.stdin.take().unwrap().write_all(message.as_bytes());
            if child.wait()?.success() && result.is_ok() {
                status("Copied message to clipboard");
                return Ok(());
            }
        }
    }
    bail!("cannot access clipboard. Check pbcopy, wl-copy, xclip or xsel")
}

pub enum Review {
    Commit,
    Regenerate,
    Cancel,
}

pub fn review(
    cli: &Cli,
    root: &Path,
    message: &mut String,
    conventional: bool,
    mut reader: impl io::BufRead,
) -> Result<Review> {
    loop {
        let action = if cli.amend {
            "Amend HEAD"
        } else {
            "Commit staged changes"
        };
        eprintln!(
            "\n{message}\n\n[Enter] {action}   [e] Edit   [r] Regenerate   [c] Copy   [q] Cancel"
        );
        eprint!("> ");
        io::stderr().flush()?;
        let mut input = String::new();
        if reader.read_line(&mut input)? == 0 {
            return Ok(Review::Cancel);
        }
        match input.trim().to_ascii_lowercase().as_str() {
            "" => match crate::message::validate(message, cli, conventional) {
                Ok(()) => return Ok(Review::Commit),
                Err(err) => eprintln!("{err}. Edit or regenerate the message."),
            },
            "q" => return Ok(Review::Cancel),
            "r" => return Ok(Review::Regenerate),
            "e" => *message = edit(root, message)?,
            "c" => {
                if let Err(err) = copy(message) {
                    eprintln!("{err}");
                }
            }
            _ => eprintln!("Choose Enter, e, r, c or q."),
        }
    }
}
