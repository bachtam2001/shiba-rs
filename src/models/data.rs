use super::{guild::Guilds, playing::Playing};
use crate::{
    game::Games,
    message::template::Templates,
    models::{config::TurtoConfig, help::HelpConfig},
    player::idle::IdleLeaves,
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
    /// The running game of guess the song, one per server, for the session only.
    pub games: Games,
    /// The idle leave countdowns, one per server, for the session only.
    pub idle: IdleLeaves,
    pub config: Arc<TurtoConfig>,
    pub help: HelpConfig,
    pub templates: Templates,
}
