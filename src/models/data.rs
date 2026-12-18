use super::{guild::Guilds, playing::Playing};
use crate::{
    message::template::Templates,
    models::{config::TurtoConfig, help::HelpConfig},
};
use serenity::all::GuildId;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::RwLock;

#[derive(Debug)]
pub struct Data {
    pub guilds: Arc<Guilds>,
    /// The one `shiba.db` every write goes to.
    pub db: sqlx::sqlite::SqlitePool,
    pub playing: Arc<RwLock<HashMap<GuildId, Playing>>>,
    pub config: Arc<TurtoConfig>,
    pub help: HelpConfig,
    pub templates: Templates,
}
