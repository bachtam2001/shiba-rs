use clap::ArgAction;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio_cron_scheduler::{Job, JobScheduler, JobSchedulerError};
use tracing::{error, info, warn};

use crate::{
    bot::Turto,
    db,
    deps::setup_ext_deps,
    message::template::Templates,
    models::{config::TurtoConfig, data::Data, guild::Guilds, help::HelpConfig},
    sched::auto_update_ytdlp,
    signal::wait_shutdown_signal,
};

/// Where the database lives when `DATABASE_URL` does not say otherwise: a file beside
/// the bot, created if it is not there yet.
const DEFAULT_DATABASE_URL: &str = "sqlite://shiba.db?mode=rwc";

#[derive(Debug, clap::Parser)]
#[command(disable_help_flag = true)]
pub struct Cli {
    #[arg(short = '?', long = "usage", action = ArgAction::Help, help = "show the usage")]
    usage: Option<bool>,

    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath, default_value = "config.toml", help = "path to config file")]
    config: PathBuf,

    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath, default_value = "guilds.json", help = "path to a guilds data file, imported once into an empty database")]
    guilds: PathBuf,

    #[arg(long, value_name = "FILE", value_hint = clap::ValueHint::FilePath, default_value = "help.toml", help = "path to help messages file")]
    help: PathBuf,

    // `alias` keeps the original misspelled `--tempaltes` flag working for
    // anyone who scripted it before the spelling was fixed. (A `///` doc comment
    // here would feed clap's help text.)
    #[arg(long, alias = "tempaltes", value_name = "FILE", value_hint = clap::ValueHint::FilePath, default_value = "templates.toml", help = "path to message templates file")]
    templates: PathBuf,
}

impl Cli {
    pub fn run(&self) {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(self.main());
    }

    /// Runs the bot, then retires the sidecar however that ended -- a shutdown
    /// signal, a gateway failure, or a startup step that gave up. The sidecar
    /// outlives its parent otherwise, it is in its own process group.
    async fn main(&self) {
        self.serve().await;
        crate::ytdl::sidecar::shutdown().await;
    }

    /// Load the config files, bring the external deps and the sidecar up, then run
    /// the bot alongside the scheduler until either ends.
    async fn serve(&self) {
        if let Err(err) = dotenvy::dotenv() {
            warn!(error = ?err, "Failed to load .env file");
        }

        let config = match TurtoConfig::load(&self.config) {
            Ok(mut config) => {
                config.shiba.apply_env(|key| std::env::var(key).ok());
                config
            }
            Err(err) => {
                error!(error = ?err, path = %self.config.display(), "failed to load config");
                return;
            }
        };

        let help = match HelpConfig::load(&self.help) {
            Ok(help) => help,
            Err(err) => {
                error!(error = ?err, path = %self.help.display(), "failed to load help");
                return;
            }
        };

        // The database first: it is what every later step reads the servers from, and an
        // unreachable one means nothing to run with.
        let database_url = match std::env::var("DATABASE_URL") {
            Ok(url) if !url.is_empty() => url,
            _ => DEFAULT_DATABASE_URL.to_string(),
        };

        let db = match db::open(&database_url).await {
            Ok(db) => db,
            Err(err) => {
                error!(error = ?err, url = %database_url, "failed to open the database");
                return;
            }
        };

        // A file written before SQLite was stored is imported once, then renamed.
        match db::import_json_once(&db, &self.guilds).await {
            Ok(true) => info!(path = %self.guilds.display(), "imported guilds data"),
            Ok(false) => (),
            Err(err) => {
                warn!(error = ?err, path = %self.guilds.display(), "failed to import guilds data")
            }
        }

        let guild_data = match Guilds::load_db(&db).await {
            Ok(data) => data,
            Err(err) => {
                error!(error = ?err, "failed to load guilds data, will start empty");
                Default::default()
            }
        };

        let templates = match Templates::load(&self.templates) {
            Ok(templates) => templates,
            Err(err) => {
                error!(error = ?err, "failed to load templates");
                return;
            }
        };

        if let Err(err) = setup_ext_deps(&config.ytdlp).await {
            error!(error = ?err, "failed to setup yt-dlp");
            return;
        }

        if let Err(err) = crate::ytdl::sidecar::init(&config.ytdlp).await {
            error!(error = ?err, "failed to start yt-dlp sidecar");
            return;
        }

        let token = match std::env::var("DISCORD_TOKEN") {
            Ok(token) => {
                if token.is_empty() {
                    error!("DISCORD_TOKEN is not set in the environment");
                    return;
                }
                token
            }
            Err(err) => {
                error!(error = ?err, "failed to load DISCORD_TOKEN from the environment");
                return;
            }
        };

        let data = Data {
            guilds: Arc::new(guild_data),
            db,
            config: Arc::new(config),
            help,
            templates,
            playing: Default::default(),
            games: Default::default(),
            idle: Default::default(),
        };

        let ytdlp = data.config.ytdlp.clone();

        let mut bot = match Turto::new(token, data).await {
            Ok(bot) => bot,
            Err(err) => {
                error!(error = ?err, "turto client failed to initialize");
                return;
            }
        };

        // No auto-save job: every change is stored where it happens, and once more on
        // shutdown.
        let auto_update_job_factory = auto_update_ytdlp(ytdlp);
        let scheduler = async move {
            let scheduler = JobScheduler::new().await?;
            scheduler
                .add(Job::new_repeated_async(
                    Duration::from_secs(86400),
                    auto_update_job_factory,
                )?)
                .await?;

            Result::<JobScheduler, JobSchedulerError>::Ok(scheduler)
        }
        .await;

        let mut scheduler = match scheduler {
            Ok(sched) => {
                if let Err(err) = sched.start().await {
                    error!(error = ?err, "scheduler error");
                    return;
                }
                sched
            }
            Err(err) => {
                error!(error = ?err, "scheduler error");
                return;
            }
        };

        tokio::select! {
            _ = wait_shutdown_signal() => (),
            result = bot.start() => {
                if let Err(err) = result {
                    error!(error = ?err, "bot client stopped");
                }
            }
        }
        bot.shutdown().await;
        let _ = scheduler.shutdown().await;
    }
}
