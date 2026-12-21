use anyhow::{Context, Result, bail};
use clap::CommandFactory;
use std::io::Write;

use crate::{
    Cli, Config, auth,
    cli::{AuthCommand, Command},
    copilot, git, install, print_output,
};

pub fn run(cli: &Cli, command: &Command) -> Result<()> {
    match command {
        Command::Login {
            with_token,
            device_code,
        } => auth::login(*with_token, *device_code),
        Command::Logout => auth::logout(),
        Command::Auth {
            command: AuthCommand::Status,
        } => auth::status(),
        Command::Update { check: true, .. } => install::check(),
        Command::Update { local, .. } => install::run(Some(*local)),
        Command::Uninstall => install::run(None),
        Command::Completions { shell } => {
            let mut buffer = Vec::new();
            clap_complete::generate(*shell, &mut Cli::command(), "gcm", &mut buffer);
            print_output(std::str::from_utf8(&buffer)?.trim_end())
        }
        Command::Models { verbose, json } => models(*verbose, *json),
        Command::Doctor => doctor(cli),
        Command::Config => {
            let repo = git::discover(&cli.repo).ok();
            let config = Config::load(repo.as_ref().map(|r| r.root.as_path()), cli)?;
            print_output(&serde_json::to_string_pretty(&config)?)
        }
        Command::Init => {
            let root = git::discover(&cli.repo)?.root;
            let path = root.join(".gcm.json");
            if root.join(".commit-message.json").exists() {
                bail!("legacy .commit-message.json exists. Migrate it to .gcm.json first");
            }
            let mut file = std::fs::File::create_new(&path).with_context(|| {
                format!(
                    "cannot create {} without overwriting an existing file",
                    path.display()
                )
            })?;
            writeln!(
                file,
                "{{\n  \"conventional\": true,\n  \"instructions\": []\n}}"
            )?;
            print_output(&format!("Created {}", path.display()))
        }
    }
}

pub fn models(verbose: bool, json: bool) -> Result<()> {
    let client = copilot::connect(verbose)?;
    let ids = client.list_models()?;
    if json {
        print_output(&serde_json::to_string(&ids)?)
    } else {
        print_output(&ids.join("\n"))
    }
}

fn doctor(cli: &Cli) -> Result<()> {
    let version = git::run_git(std::path::Path::new("."), &["--version"])?;
    print_output(version.trim())?;
    let repo = git::discover(&cli.repo).ok();
    if let Some(repo) = &repo {
        print_output(&format!(
            "Repository {} ({})",
            repo.root.display(),
            repo.branch
        ))?;
        crate::privacy::Filter::load(&repo.root, &[])?;
    } else {
        print_output("Outside a Git worktree. Checking global settings.")?;
    }
    let config = Config::load(repo.as_ref().map(|r| r.root.as_path()), cli)?;
    let client = copilot::connection(true, false)?;
    let model = config.model.as_str();
    print_output(&format!("Configuration OK. Selected model {model}"))?;
    let models = client.list_models()?;
    if !(matches!(client, copilot::CopilotClient::Cli(_)) && model == "auto")
        && !models.iter().any(|id| id == model)
    {
        bail!("selected model unavailable. Run `gcm models` and select a listed model");
    }
    print_output("Copilot credentials and model access OK")
}
