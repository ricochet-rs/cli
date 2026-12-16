use anyhow::Result;
use clap::{Parser, Subcommand};
use colored::Colorize;
use ricochet_cli::{OutputFormat, app, commands, config::Config, item, task, update};
use ricochet_core::content::OwnershipScope;

// App specific methods go in `src/app/`
// Task specific methods go in `src/task`
// Shared methods for in `src/commands/item`

#[derive(Parser)]
#[command(name = "ricochet")]
#[command(about = "Ricochet CLI", long_about = None)]
#[command(disable_version_flag = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Server URL (can also be set with RICOCHET_SERVER environment variable)
    #[arg(
        global = true,
        short = 'S',
        long,
        env = "RICOCHET_SERVER",
        help_heading = "Global Options"
    )]
    server: Option<String>,

    /// Output format. `json` and `yaml` write the payload to stdout and everything else to stderr
    #[arg(
        global = true,
        short = 'F',
        long,
        default_value = "table",
        value_enum,
        help_heading = "Global Options"
    )]
    format: OutputFormat,

    /// Enable debug output on stderr, including HTTP connection and proxy details (filter with RUST_LOG)
    #[arg(global = true, long, help_heading = "Global Options")]
    debug: bool,

    /// Print version
    #[arg(short = 'V', long)]
    version: bool,
}

#[derive(Subcommand)]
enum Commands {
    /// Authenticate with a Ricochet server
    Login {
        /// API key (can also be provided interactively)
        #[arg(short = 'k', long)]
        api_key: Option<String>,
        /// Do not attempt to open a browser, designed for headless sessions
        #[arg(long, conflicts_with = "api_key")]
        no_browser: bool,
    },
    /// Remove stored credentials
    Logout,
    /// Deploy content to a Ricochet server
    ///
    /// Under `-F json`, deploy writes one JSON event per line.
    /// A local deploy reports `bundling` and then `uploading` as the bundle is sent.
    /// With `--follow`, the log lines follow as `ricochet log -F json` writes them, until the deployment settles.
    /// A server that reports restore progress adds `queued` while the restore waits its turn and `restoring` before the log lines, or `cancelling` when the restore is being stopped.
    /// Every deploy ends with `done`, which carries the server's response, or with `error`, whose `kind` is `project`, `auth`, `network`, `rejected` or `server`.
    Deploy {
        /// Path to the content directory or bundle
        #[arg(default_value = ".")]
        path: std::path::PathBuf,
        /// Name for the deployment
        #[arg(short = 'n', long)]
        name: Option<String>,
        /// Description for the deployment
        #[arg(short = 'd', long)]
        description: Option<String>,
        /// Set an environment variable on the initial deployment.
        /// `KEY=VALUE` sets it directly; `KEY` alone resolves the value from
        /// .env, .Renviron, or the calling environment. Repeatable.
        #[arg(short = 'e', long = "env", value_name = "KEY[=VALUE]")]
        env: Vec<String>,
        /// List the files in a deployment bundle without deploying
        #[arg(long, conflicts_with_all = ["git", "env"])]
        dry_run: bool,
        /// Stream the deployment's logs until it finishes
        #[arg(short = 'f', long, conflicts_with_all = ["git", "dry_run"])]
        follow: bool,
        /// Number of latest log lines to keep on screen, up to the terminal height, or `all` to print every line
        #[arg(long, requires = "follow")]
        lines: Option<commands::log::Lines>,
        /// Apply `_ricochet.toml` settings when redeploying an existing item
        #[arg(long, conflicts_with_all = ["git", "dry_run"])]
        update_settings: bool,
        /// Deploy from a Git repository instead of a local bundle.
        /// Accepts `https://host/owner/repo`, `ssh://git@host/owner/repo` or `git@host:owner/repo`,
        /// and a GitHub, GitLab or Forgejo folder URL such as `https://github.com/owner/repo/tree/main/app`,
        /// which also sets the branch and path.
        #[arg(long)]
        git: Option<String>,
        /// Git branch to deploy (only with --git)
        #[arg(long, requires = "git")]
        branch: Option<String>,
        /// Subdirectory within the Git repo containing _ricochet.toml (only with --git)
        #[arg(long = "path", requires = "git")]
        repo_path: Option<String>,
        /// Path to a local _ricochet.toml to use instead of the one in the repo (only with --git)
        #[arg(long = "config", requires = "git")]
        config_path: Option<std::path::PathBuf>,
        /// Git credential ID to use for private repos (only with --git)
        #[arg(long, requires = "git")]
        credential: Option<String>,
    },
    /// Delete a content item
    Delete {
        /// Content item ID (ULID)
        id: String,
        /// Skip confirmation
        #[arg(short = 'f', long)]
        force: bool,
    },
    /// Stream a log
    ///
    /// With `--deployment`, the deployment's restore logs follow in turn, one per architecture, as `deploy --follow` writes them.
    Log {
        /// Log ID (ULID)
        #[arg(required_unless_present = "deployment", conflicts_with = "deployment")]
        id: Option<String>,
        /// Stream the restore logs of this deployment (ULID) instead of a single log
        #[arg(short = 'd', long, value_name = "DEPLOYMENT_ID")]
        deployment: Option<String>,
        /// Number of latest lines to keep on screen, up to the terminal height, or `all` to print every line
        #[arg(short = 'n', long)]
        lines: Option<commands::log::Lines>,
    },
    /// Invoke a task (deprecated: use `ricochet task invoke` instead)
    #[command(hide = true)]
    Invoke {
        /// Content item ID (ULID)
        id: String,
    },
    /// Show configuration
    Config {
        /// Show full configuration including sensitive values
        #[arg(short = 'A', long)]
        show_all: bool,
    },
    /// Report deployable content in a directory without writing anything
    Detect {
        /// Directory to inspect (defaults to current directory)
        #[arg(default_value = ".")]
        path: std::path::PathBuf,
    },
    /// Initialize a new Ricochet deployment
    ///
    /// Prompts for each setting not given as a flag.
    /// With `--content-type`, `--entrypoint`, `--name` and `--access-type` it asks nothing, so it runs without a terminal and leaves the item unscheduled.
    Init {
        /// Directory to initialize (defaults to current directory)
        #[arg(default_value = ".")]
        path: std::path::PathBuf,
        /// Overwrite existing _ricochet.toml file without confirmation
        #[arg(long)]
        overwrite: bool,
        /// Preview the _ricochet.toml without saving to file
        #[arg(long)]
        dry_run: bool,
        /// Content type, spelled as in _ricochet.toml, such as `shiny` or `quarto-py`
        #[arg(long, value_parser = commands::init::parse_toml_value::<ricochet_core::content::ContentType>)]
        content_type: Option<ricochet_core::content::ContentType>,
        /// Entrypoint, relative to the directory
        #[arg(long)]
        entrypoint: Option<std::path::PathBuf>,
        /// Content item name
        #[arg(long)]
        name: Option<String>,
        /// Who can open the item: `private`, `internal` or `external`
        #[arg(long, value_parser = commands::init::parse_toml_value::<ricochet_core::content::AccessType>)]
        access_type: Option<ricochet_core::content::AccessType>,
    },
    /// Move content from another hosting service onto Ricochet
    Migrate {
        #[command(subcommand)]
        command: MigrateCommands,
    },
    /// Check `_ricochet.toml` in an editor, as a language server speaking LSP over stdio
    Lsp,
    /// Serve the CLI as an MCP server
    Mcp,
    /// Manage deployed app items
    App {
        #[command(subcommand)]
        command: ItemCommands,
    },
    /// Manage deployed task items
    Task {
        #[command(subcommand)]
        command: TaskCommands,
    },
    /// Manage configured Ricochet servers
    Server {
        #[command(subcommand)]
        command: ServerCommands,
    },
    /// Manage the current user's account
    User {
        #[command(subcommand)]
        command: UserCommands,
    },
    /// Update the ricochet CLI to the latest version
    #[command(hide = true)]
    SelfUpdate {
        /// Force reinstall even if already on the latest version
        #[arg(short = 'f', long)]
        force: bool,
        /// Check for a newer version and report it without updating
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage the ricochet CLI itself
    #[command(name = "self")]
    Self_ {
        #[command(subcommand)]
        command: SelfCommands,
    },
    /// Generate markdown documentation (hidden command)
    #[command(hide = true)]
    GenerateDocs,
}

#[derive(Subcommand)]
enum MigrateCommands {
    /// Migrate applications from shinyapps.io
    ///
    /// `list` and `pull` read the account through the token and secret under Account > Tokens on shinyapps.io.
    /// Each migrated application becomes a directory with a `_ricochet.toml` and a lockfile, ready for `ricochet deploy`.
    Shinyapps {
        #[command(subcommand)]
        command: ShinyappsCommands,
    },
}

#[derive(Subcommand)]
enum ShinyappsCommands {
    /// List the applications of a shinyapps.io account
    List {
        #[command(flatten)]
        account: commands::migrate::ShinyappsAccount,
    },
    /// Download applications from shinyapps.io and convert each into a deployable directory
    Pull {
        /// Names of the applications to migrate
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        apps: Vec<String>,
        /// Migrate every application of the account
        #[arg(long)]
        all: bool,
        /// Directory to create one subdirectory per application in
        #[arg(short = 'o', long, default_value = ".")]
        out: std::path::PathBuf,
        /// Who can open the migrated items. Defaults to `external` for public applications and `private` otherwise
        #[arg(long, value_parser = commands::init::parse_toml_value::<ricochet_core::content::AccessType>)]
        access_type: Option<ricochet_core::content::AccessType>,
        #[command(flatten)]
        account: commands::migrate::ShinyappsAccount,
    },
    /// Convert a bundle downloaded from shinyapps.io or Posit Connect into a deployable directory
    Convert {
        /// Bundle archive (`.tar.gz`), or an extracted bundle directory to convert in place
        source: std::path::PathBuf,
        /// Directory to extract an archive into. Defaults to the archive's name
        #[arg(short = 'o', long)]
        out: Option<std::path::PathBuf>,
        /// Content item name. Defaults to the directory name
        #[arg(short = 'n', long)]
        name: Option<String>,
        /// Who can open the item: `private`, `internal` or `external`
        #[arg(long, default_value = "private", value_parser = commands::init::parse_toml_value::<ricochet_core::content::AccessType>)]
        access_type: ricochet_core::content::AccessType,
    },
}

#[derive(Subcommand)]
enum ItemCommands {
    /// Fetch the remote _ricochet.toml for an item
    Toml {
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// List deployed app content items
    List {
        /// Filter by content type
        #[arg(short = 't', long)]
        content_type: Option<String>,
        /// Show only active deployments (status: deployed, running, or success)
        #[arg(short = 'a', long)]
        active_only: bool,
        /// List every item on the instance (requires "Administrator" role)
        #[arg(long)]
        all: bool,
        /// Sort by field(s) - comma-separated for multiple (e.g., "name,updated" or "status,name")
        /// Prefix with '-' for descending order (e.g., "-updated,name")
        #[arg(short = 's', long)]
        sort: Option<String>,
    },
    /// List running instances
    Instances {
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Stop a running instance, or all instances if no instance ID is given
    Stop {
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        id: Option<String>,
        /// Instance ID to stop. If not provided, stops all instances
        pid: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Show the diff between the local _ricochet.toml and the deployed item.
    /// Use the `update` subcommand to apply it.
    Settings {
        #[command(subcommand)]
        command: Option<SettingsCommands>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Manage deployments for an app
    Deployment {
        #[command(subcommand)]
        command: DeploymentCommands,
    },
    /// Manage environment variables for an app
    EnvVars {
        #[command(subcommand)]
        command: EnvVarsCommands,
    },
}

#[derive(Subcommand)]
enum TaskCommands {
    /// List deployed task content items
    List {
        /// Filter by content type
        #[arg(short = 't', long)]
        content_type: Option<String>,
        /// Show only active deployments (status: deployed, running, or success)
        #[arg(short = 'a', long)]
        active_only: bool,
        /// List every item on the instance (requires "Administrator" role)
        #[arg(long)]
        all: bool,
        /// Sort by field(s) - comma-separated for multiple (e.g., "name,updated" or "status,name")
        /// Prefix with '-' for descending order (e.g., "-updated,name")
        #[arg(short = 's', long)]
        sort: Option<String>,
    },
    /// Fetch the remote _ricochet.toml for a task
    Toml {
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Invoke a task
    ///
    /// With `--follow` under `-F json`, invoke writes one JSON record per line.
    /// The first is `{"event":"invoked",...}` with the run's `id`, and the log lines follow as `ricochet log -F json` writes them.
    /// The last is `{"event":"done",...}` with the finished run that `--wait` prints, including its `status`, `started` and `ended`.
    /// When the run cannot be started or followed to its end, the last is `{"event":"error",...}`, whose `kind` is `project`, `auth`, `network`, `rejected` or `server`.
    Invoke {
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
        /// Wait for the run to finish, and exit with an error unless it succeeds
        #[arg(short = 'w', long)]
        wait: bool,
        /// Stream the run's logs until it finishes
        #[arg(short = 'f', long, conflicts_with = "wait")]
        follow: bool,
    },
    /// Inspect runs of a task
    Invocation {
        #[command(subcommand)]
        command: InvocationCommands,
    },
    /// Set or update the schedule for a task
    Schedule {
        /// Content item ID (ULID)
        id: String,
        /// Cron expression (e.g. "0 9 * * 1-5" for weekdays at 9am)
        schedule: String,
    },
    /// Show the diff between the local _ricochet.toml and the deployed item.
    /// Use the `update` subcommand to apply it.
    Settings {
        #[command(subcommand)]
        command: Option<SettingsCommands>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Manage deployments for a task
    Deployment {
        #[command(subcommand)]
        command: DeploymentCommands,
    },
    /// Manage environment variables for a task
    EnvVars {
        #[command(subcommand)]
        command: EnvVarsCommands,
    },
}

#[derive(Subcommand)]
enum InvocationCommands {
    /// Show the status of a task run
    Get {
        /// Content item ID (ULID)
        id: String,
        /// Invocation ID, as printed by `ricochet task invoke`
        invocation_id: String,
    },
}

#[derive(Subcommand)]
enum EnvVarsCommands {
    /// List the names of an item's environment variables
    Get {
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Delete an environment variable by name
    Delete {
        /// Environment variable name
        name: String,
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        #[arg(short = 'i', long)]
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
        /// Skip confirmation
        #[arg(short = 'f', long)]
        force: bool,
    },
    /// Set (upsert) environment variables, leaving others untouched
    Set {
        /// Variables to set. `KEY=VALUE` sets it directly. `KEY` alone resolves
        /// the value from .env, .Renviron, or the calling environment.
        #[arg(value_name = "KEY[=VALUE]", required = true)]
        env: Vec<String>,
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        #[arg(short = 'i', long)]
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
    },
    /// Replace all environment variables (any not listed are deleted)
    Replace {
        /// Variables to set. `KEY=VALUE` sets it directly. `KEY` alone resolves
        /// the value from .env, .Renviron, or the calling environment. Omit
        /// entirely to delete all environment variables.
        #[arg(value_name = "KEY[=VALUE]")]
        env: Vec<String>,
        /// Content item ID (ULID). If not provided, will read from local _ricochet.toml
        #[arg(short = 'i', long)]
        id: Option<String>,
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
        /// Skip confirmation
        #[arg(short = 'f', long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum DeploymentCommands {
    /// List deployments for a content item
    List {
        /// Content item ID (ULID)
        id: String,
        /// Fields to display: 'all' or comma-separated names
        /// (id, status, deployed_at, deployed_by, content_id, requested_ver, matched_ver, git_hash)
        #[arg(long, value_delimiter = ',')]
        fields: Option<Vec<String>>,
    },
    /// Get a specific deployment
    Get {
        /// Deployment ID (ULID)
        id: String,
    },
}

#[derive(Subcommand)]
enum SettingsCommands {
    /// Apply local _ricochet.toml settings to the server
    Update {
        /// Path to _ricochet.toml file
        #[arg(short = 'p', long)]
        path: Option<std::path::PathBuf>,
        /// Skip the confirmation prompt
        #[arg(short = 'f', long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum ServerCommands {
    /// List all configured servers
    List,
    /// Add a new server
    Add {
        /// Server name (e.g., 'production', 'staging', 'local')
        name: String,
        /// Server URL (must include http:// or https://)
        url: String,
        /// Set this server as the default
        #[arg(long)]
        default: bool,
        /// Proxy to use when sending requests. Supports http, https, socks5 or socks5h URL.
        #[arg(long, value_name = "URL")]
        proxy: Option<ricochet_cli::config::proxy::ProxyUrl>,
        /// Comma-separated hosts to reach without the proxy
        #[arg(long, value_name = "HOSTS", requires = "proxy")]
        no_proxy: Option<ricochet_cli::config::proxy::NoProxy>,
    },
    /// Remove a server
    Remove {
        /// Server name to remove
        name: String,
        /// Skip confirmation prompt
        #[arg(short = 'f', long)]
        force: bool,
    },
    /// Set the default server
    SetDefault {
        /// Server name to set as default
        name: String,
    },
}

#[derive(Subcommand)]
enum UserCommands {
    /// List Git credentials
    Credentials {
        /// Filter by user ID (admins only)
        #[arg(long)]
        user_id: Option<String>,
        /// Filter by credential type
        #[arg(long, value_enum)]
        r#type: Option<CredentialType>,
    },
}

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum CredentialType {
    Ssh,
    Https,
}

impl From<CredentialType> for ricochet_core::config::git::GitProtocol {
    fn from(value: CredentialType) -> Self {
        match value {
            CredentialType::Ssh => ricochet_core::config::git::GitProtocol::Ssh,
            CredentialType::Https => ricochet_core::config::git::GitProtocol::Https,
        }
    }
}

#[derive(Subcommand)]
enum SelfCommands {
    /// Update the ricochet CLI to the latest version
    Update {
        /// Force reinstall even if already on the latest version
        #[arg(short = 'f', long)]
        force: bool,
        /// Check for a newer version and report it without updating
        #[arg(long)]
        dry_run: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let default_filter = if cli.debug {
        Some("ricochet=debug,ricochet_cli=debug,reqwest=debug,hyper_util=debug")
    } else if matches!(cli.command, Some(Commands::Mcp | Commands::Lsp)) {
        Some("ricochet_cli=warn")
    } else {
        None
    };
    if let Some(default_filter) = default_filter {
        let filter = tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(default_filter));
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
            .init();
    }

    // Handle version flag
    if cli.version {
        commands::update::print_version();
        return Ok(());
    }

    if matches!(cli.command, Some(Commands::Lsp)) {
        return commands::lsp::RicochetLsp::default().spawn();
    }

    // Load or initialize config
    let mut config = Config::load()?;

    let needs_server = !matches!(
        cli.command,
        None | Some(
            Commands::Logout
                | Commands::Deploy { dry_run: true, .. }
                | Commands::Config { .. }
                | Commands::Migrate { .. }
                | Commands::Detect { .. }
                | Commands::Init { .. }
                | Commands::Lsp
                | Commands::Mcp
                | Commands::Server { .. }
                | Commands::SelfUpdate { .. }
                | Commands::Self_ { .. }
                | Commands::GenerateDocs
        )
    );
    if needs_server
        && cli.server.is_none()
        && config.servers.is_empty()
        && !ricochet_cli::utils::is_non_interactive()
    {
        config.configure_first_server()?;
    }

    let check_updates = !matches!(
        cli.command,
        None | Some(
            Commands::Lsp
                | Commands::Mcp
                | Commands::SelfUpdate { .. }
                | Commands::Self_ { .. }
                | Commands::GenerateDocs
        )
    );
    let update_handle = if check_updates {
        update::UpdateCache::trigger_background_check(&config)
    } else {
        None
    };

    let outcome = async {
        match cli.command {
            Some(Commands::Login {
                api_key,
                no_browser,
            }) => {
                let flow = if no_browser {
                    commands::auth::LoginFlow::PastedKey
                } else {
                    commands::auth::LoginFlow::Browser
                };
                commands::auth::login(
                    &mut config,
                    cli.server.as_deref(),
                    api_key,
                    flow,
                    cli.format,
                )
                .await?;
            }
            Some(Commands::Logout) => {
                commands::auth::logout(&mut config, cli.server.as_deref(), cli.format)?;
            }
            Some(Commands::Deploy {
                path,
                name,
                description,
                env,
                dry_run,
                follow,
                lines,
                update_settings,
                git,
                branch,
                repo_path,
                config_path,
                credential,
            }) => {
                if dry_run {
                    commands::deploy::deploy_dry_run(&path, cli.format)?;
                } else {
                    let deployed = if let Some(git) = git {
                        commands::deploy::deploy_git(
                            &config,
                            cli.server.as_deref(),
                            git,
                            branch,
                            repo_path,
                            config_path,
                            credential,
                            cli.format,
                        )
                        .await
                    } else {
                        commands::deploy::deploy(
                            &config,
                            cli.server.as_deref(),
                            path,
                            name,
                            description,
                            env,
                            if follow {
                                commands::deploy::AfterUpload::FollowLogs(lines)
                            } else {
                                commands::deploy::AfterUpload::Exit
                            },
                            if update_settings {
                                item::settings::SettingsSync::Apply
                            } else {
                                item::settings::SettingsSync::Warn
                            },
                            cli.format,
                            cli.debug,
                        )
                        .await
                    };
                    commands::deploy::emit_error_event(cli.format, deployed)?;
                }
            }
            Some(Commands::Delete { id, force }) => {
                commands::delete::delete(&config, cli.server.as_deref(), &id, force, cli.format)
                    .await?;
            }
            Some(Commands::Log {
                id,
                deployment,
                lines,
            }) => match (id, deployment) {
                (Some(id), _) => {
                    commands::log::follow_log(
                        &config,
                        cli.server.as_deref(),
                        &id,
                        lines,
                        cli.format,
                    )
                    .await?;
                }
                (None, Some(deployment)) => {
                    commands::log::follow_deployment(
                        &config,
                        cli.server.as_deref(),
                        &deployment,
                        lines,
                        cli.format,
                    )
                    .await?;
                }
                (None, None) => unreachable!("clap requires a log ID or --deployment"),
            },
            Some(Commands::Invoke { id }) => {
                eprintln!(
                    "{} `ricochet invoke` is deprecated. Use `ricochet task invoke` instead.",
                    "warning:".yellow().bold()
                );
                item::invoke::invoke(
                    &config,
                    cli.server.as_deref(),
                    Some(&id),
                    None,
                    item::invoke::Follow::Detach,
                    cli.format,
                )
                .await?;
            }
            Some(Commands::Config { show_all }) => {
                commands::config::show(&config, show_all, cli.format)?;
            }
            Some(Commands::Migrate {
                command: MigrateCommands::Shinyapps { command },
            }) => match command {
                ShinyappsCommands::List { account } => {
                    commands::migrate::list(&account, cli.format).await?;
                }
                ShinyappsCommands::Pull {
                    apps,
                    all,
                    out,
                    access_type,
                    account,
                } => {
                    let selection = if all {
                        commands::migrate::Selection::All
                    } else {
                        commands::migrate::Selection::Named(apps)
                    };
                    commands::migrate::pull(&account, selection, &out, access_type, cli.format)
                        .await?;
                }
                ShinyappsCommands::Convert {
                    source,
                    out,
                    name,
                    access_type,
                } => {
                    commands::migrate::convert(&source, out, name, access_type, cli.format)?;
                }
            },
            Some(Commands::Detect { path }) => {
                commands::detect::detect(&path, cli.format)?;
            }
            Some(Commands::Init {
                path,
                overwrite,
                dry_run,
                content_type,
                entrypoint,
                name,
                access_type,
            }) => {
                let answers = commands::init::InitAnswers {
                    content_type,
                    entrypoint,
                    name,
                    access_type,
                };
                commands::init::init_rico_toml(&path, overwrite, dry_run, answers, cli.format)?;
            }

            Some(Commands::Lsp) => unreachable!("lsp is served before the config loads"),
            Some(Commands::Mcp) => {
                return commands::mcp::serve_mcp(&config, cli.server.as_deref()).await;
            }
            Some(Commands::App { command }) => match command {
                ItemCommands::Toml { id, path } => {
                    item::toml::get_toml(&config, cli.server.as_deref(), id, path, cli.format)
                        .await?;
                }
                ItemCommands::List {
                    content_type,
                    active_only,
                    all,
                    sort,
                } => {
                    commands::list::list(
                        &config,
                        cli.server.as_deref(),
                        commands::list::ListKind::App,
                        if all {
                            OwnershipScope::All
                        } else {
                            OwnershipScope::Owned
                        },
                        content_type,
                        active_only,
                        sort,
                        cli.format,
                        cli.debug,
                    )
                    .await?;
                }
                ItemCommands::Instances { id, path } => {
                    app::instances::list_instances(
                        &config,
                        cli.server.as_deref(),
                        id.as_deref(),
                        path.as_deref(),
                        cli.format,
                    )
                    .await?;
                }
                ItemCommands::Stop { id, pid, path } => {
                    app::instances::stop_instance(
                        &config,
                        cli.server.as_deref(),
                        id.as_deref(),
                        pid.as_deref(),
                        path.as_deref(),
                        cli.format,
                    )
                    .await?;
                }
                ItemCommands::Settings { command, path } => match command {
                    None => {
                        item::settings::preview(
                            &config,
                            cli.server.as_deref(),
                            path.as_deref(),
                            cli.format,
                        )
                        .await?;
                    }
                    Some(SettingsCommands::Update {
                        path: update_path,
                        force,
                    }) => {
                        let resolved = update_path.or(path);
                        item::settings::update(
                            &config,
                            cli.server.as_deref(),
                            resolved.as_deref(),
                            force,
                            cli.format,
                        )
                        .await?;
                    }
                },
                ItemCommands::Deployment { command } => match command {
                    DeploymentCommands::List { id, fields } => {
                        item::deployment::list_deployments(
                            &config,
                            cli.server.as_deref(),
                            &id,
                            fields,
                            cli.format,
                        )
                        .await?;
                    }
                    DeploymentCommands::Get { id } => {
                        item::deployment::get_deployment(
                            &config,
                            cli.server.as_deref(),
                            &id,
                            cli.format,
                        )
                        .await?;
                    }
                },
                ItemCommands::EnvVars { command } => match command {
                    EnvVarsCommands::Get { id, path } => {
                        item::env_vars::get_env_vars(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            cli.format,
                        )
                        .await?;
                    }
                    EnvVarsCommands::Delete {
                        name,
                        id,
                        path,
                        force,
                    } => {
                        item::env_vars::delete_env_var(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            &name,
                            force,
                            cli.format,
                        )
                        .await?;
                    }
                    EnvVarsCommands::Set { id, path, env } => {
                        item::env_vars::set_env_vars(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            &env,
                            cli.format,
                        )
                        .await?;
                    }
                    EnvVarsCommands::Replace {
                        id,
                        path,
                        env,
                        force,
                    } => {
                        item::env_vars::replace_env_vars(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            &env,
                            force,
                            cli.format,
                        )
                        .await?;
                    }
                },
            },
            Some(Commands::Task { command }) => match command {
                TaskCommands::List {
                    content_type,
                    active_only,
                    all,
                    sort,
                } => {
                    commands::list::list(
                        &config,
                        cli.server.as_deref(),
                        commands::list::ListKind::Task,
                        if all {
                            OwnershipScope::All
                        } else {
                            OwnershipScope::Owned
                        },
                        content_type,
                        active_only,
                        sort,
                        cli.format,
                        cli.debug,
                    )
                    .await?;
                }
                TaskCommands::Toml { id, path } => {
                    item::toml::get_toml(&config, cli.server.as_deref(), id, path, cli.format)
                        .await?;
                }
                TaskCommands::Invoke {
                    id,
                    path,
                    wait,
                    follow,
                } => {
                    let follow = if follow {
                        item::invoke::Follow::Logs
                    } else if wait {
                        item::invoke::Follow::UntilFinished
                    } else {
                        item::invoke::Follow::Detach
                    };
                    item::invoke::invoke(
                        &config,
                        cli.server.as_deref(),
                        id.as_deref(),
                        path.as_deref(),
                        follow,
                        cli.format,
                    )
                    .await?;
                }
                TaskCommands::Invocation {
                    command: InvocationCommands::Get { id, invocation_id },
                } => {
                    task::invocation::get(
                        &config,
                        cli.server.as_deref(),
                        &id,
                        &invocation_id,
                        cli.format,
                    )
                    .await?;
                }
                TaskCommands::Schedule { id, schedule } => {
                    item::schedule::schedule_task(
                        &config,
                        cli.server.as_deref(),
                        &id,
                        &schedule,
                        cli.format,
                    )
                    .await?;
                }
                TaskCommands::Settings { command, path } => match command {
                    None => {
                        item::settings::preview(
                            &config,
                            cli.server.as_deref(),
                            path.as_deref(),
                            cli.format,
                        )
                        .await?;
                    }
                    Some(SettingsCommands::Update {
                        path: update_path,
                        force,
                    }) => {
                        let resolved = update_path.or(path);
                        item::settings::update(
                            &config,
                            cli.server.as_deref(),
                            resolved.as_deref(),
                            force,
                            cli.format,
                        )
                        .await?;
                    }
                },
                TaskCommands::Deployment { command } => match command {
                    DeploymentCommands::List { id, fields } => {
                        item::deployment::list_deployments(
                            &config,
                            cli.server.as_deref(),
                            &id,
                            fields,
                            cli.format,
                        )
                        .await?;
                    }
                    DeploymentCommands::Get { id } => {
                        item::deployment::get_deployment(
                            &config,
                            cli.server.as_deref(),
                            &id,
                            cli.format,
                        )
                        .await?;
                    }
                },
                TaskCommands::EnvVars { command } => match command {
                    EnvVarsCommands::Get { id, path } => {
                        item::env_vars::get_env_vars(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            cli.format,
                        )
                        .await?;
                    }
                    EnvVarsCommands::Delete {
                        name,
                        id,
                        path,
                        force,
                    } => {
                        item::env_vars::delete_env_var(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            &name,
                            force,
                            cli.format,
                        )
                        .await?;
                    }
                    EnvVarsCommands::Set { id, path, env } => {
                        item::env_vars::set_env_vars(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            &env,
                            cli.format,
                        )
                        .await?;
                    }
                    EnvVarsCommands::Replace {
                        id,
                        path,
                        env,
                        force,
                    } => {
                        item::env_vars::replace_env_vars(
                            &config,
                            cli.server.as_deref(),
                            id.as_deref(),
                            path.as_deref(),
                            &env,
                            force,
                            cli.format,
                        )
                        .await?;
                    }
                },
            },
            Some(Commands::Server { command }) => match command {
                ServerCommands::List => {
                    commands::server::list(&config, cli.format)?;
                }
                ServerCommands::Add {
                    name,
                    url,
                    default,
                    proxy,
                    no_proxy,
                } => {
                    let proxy = proxy.map(|url| ricochet_cli::config::proxy::ProxyConfig {
                        url,
                        no_proxy: no_proxy.unwrap_or_default(),
                    });
                    commands::server::add(&mut config, name, url, default, proxy, cli.format)?;
                }
                ServerCommands::Remove { name, force } => {
                    commands::server::remove(&mut config, name, force, cli.format)?;
                }
                ServerCommands::SetDefault { name } => {
                    commands::server::set_default(&mut config, name, cli.format)?;
                }
            },
            Some(Commands::User { command }) => match command {
                UserCommands::Credentials { user_id, r#type } => {
                    commands::user::list_credentials(
                        &config,
                        cli.server.as_deref(),
                        user_id.as_deref(),
                        r#type.map(Into::into),
                        cli.format,
                    )
                    .await?;
                }
            },
            Some(Commands::SelfUpdate { force, dry_run }) => {
                eprintln!(
                    "{} `ricochet self-update` is deprecated. Use `ricochet self update` instead.",
                    "warning:".yellow().bold()
                );
                commands::update::self_update(force, dry_run).await?;
            }
            Some(Commands::Self_ { command }) => match command {
                SelfCommands::Update { force, dry_run } => {
                    commands::update::self_update(force, dry_run).await?;
                }
            },
            Some(Commands::GenerateDocs) => {
                let markdown = clap_markdown::help_markdown::<Cli>();
                println!("{}", markdown);
            }
            None => {
                // No command provided, print help
                use clap::CommandFactory;
                Cli::command().print_help()?;
            }
        }
        Ok(())
    }
    .await;

    if check_updates {
        if outcome.is_ok()
            && let Some(cache) = update::UpdateCache::load()
        {
            cache.maybe_notify(&config);
        }
        if let Some(handle) = update_handle
            && let Ok(Ok(update::UpdateCheckOutcome::DisableChecks(failures))) =
                tokio::time::timeout(std::time::Duration::from_millis(250), handle).await
        {
            config.disable_update_checks(failures);
        }
    }

    outcome
}
