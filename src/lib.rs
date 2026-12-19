// A newer clippy flags every `Result<_, CommandError>` (serenity::Error is large); boxing it touches every command.
#![allow(clippy::result_large_err)]

pub(crate) use turto_macros::turto_command;

pub mod bot;
pub mod cli;
pub mod commands;
pub mod db;
pub mod deps;
pub mod game;
pub mod handlers;
pub mod log;
pub mod message;
pub mod models;
pub mod player;
pub mod sched;
pub mod shiba;
pub mod signal;
pub mod utils;
pub mod ytdl;
