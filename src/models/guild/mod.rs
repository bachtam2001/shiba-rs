use crate::{
    db,
    utils::json::{read_json, write_json},
};
use dashmap::DashMap;
use serenity::all::GuildId;
use std::{
    ops::{Deref, DerefMut},
    path::Path,
};

pub mod config;
pub mod repeat;

pub mod data;
use data::GuildData;

pub mod volume;

#[derive(Debug, Default)]
pub struct Guilds(DashMap<GuildId, GuildData>);

impl Deref for Guilds {
    type Target = DashMap<GuildId, GuildData>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Guilds {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Guilds {
    /// Read a `guilds.json` file. Kept only for the one import of a file written before
    /// SQLite; every later start reads the database.
    pub fn load(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let map = read_json(path)?;
        Ok(Self(map))
    }

    /// Write a `guilds.json` file, used only by the import.
    pub fn save(&self, path: impl AsRef<Path>) -> std::io::Result<usize> {
        write_json(&self.0, path)
    }

    /// Build the map from the database, the state a restart comes back from.
    pub async fn load_db(database: &sqlx::sqlite::SqlitePool) -> Result<Self, sqlx::Error> {
        let map = db::load_all(database).await?;
        Ok(Self(map))
    }

    /// Write every server's row in one transaction, on shutdown.
    pub async fn save_db(&self, database: &sqlx::sqlite::SqlitePool) -> Result<usize, sqlx::Error> {
        db::save_all(database, self).await
    }
}
