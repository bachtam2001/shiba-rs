use paste::paste;
use serde::{Deserialize, Serialize};
use serenity::model::prelude::{ChannelId, GuildId, UserId};
use std::{collections::HashMap, path::Path, sync::Arc};
use tracing::warn;

/// Define config structs
///
/// # What does this do?
/// - Define config struct
/// - Define function returning default value for each field
/// - Implement [`Default`] for it
/// - Let serde to use the default function
/// - Forward outer attributes (doc comments included) on the struct and on each field
macro_rules! define_config {
    ($(#[$meta:meta])* $vis:vis struct $name:ident {
        $($(#[$field_meta:meta])* $v:vis $field:ident: $typ:ty = $def:expr),* $(,)?
    }) => {
        paste! {
            $(#[$meta])*
            #[derive(Debug, Serialize, Deserialize)]
            $vis struct $name {
                $(
                    $(#[$field_meta])*
                    #[serde(default = $name "::default_" $field)]
                    $v $field: $typ,
                )*
            }

            impl Default for $name {
                fn default() -> Self {
                    Self {
                        $($field: Self::[<default_ $field>](),)*
                    }
                }
            }

            impl $name {
                $(
                    #[inline]
                    fn [<default_ $field>]() -> $typ {
                        $def
                    }
                )*
            }
        }

    };
}

define_config! {
    /// The config of the bot, loaded from `config.toml`
    pub struct TurtoConfig {
        /// Whether seeking is allowed, seeking can be "expensive" and cause the bot lagging
        pub allow_seek: bool = true,
        /// Whether backward seeking is allowed, it is usually more "expensive" than forward seeking
        pub allow_backward_seek: bool = false,
        /// The duration limitation of seeking, denoted by seconds
        pub seek_limit: u64 = 600,
        /// Only one command can be invoked in this amount of seconds, counted per guild
        pub command_delay: u64 = 1,
        /// The owner of this bot, denoted by a Discord user id
        pub owner: Option<UserId> = None,
        /// Whether the data is saved at intervals, otherwise it is only saved on shutdown
        pub auto_save: bool = true,
        /// The interval of auto saving, denoted by seconds
        pub auto_save_interval: u64 = 3600,
        /// The config of the yt-dlp sidecar
        pub ytdlp: Arc<YtdlpConfig> = Arc::new(YtdlpConfig::default()),
        /// The config of Shiba's own commands, the `[shiba]` table of `config.toml`
        pub shiba: ShibaConfig = ShibaConfig::default(),
    }
}

define_config! {
    /// Shiba's own settings, corresponding to the `[shiba]` table of `config.toml`. The
    /// defaults are the ids the Python Shiba hardcoded, so a config file that never
    /// mentions `[shiba]` behaves like it did.
    pub struct ShibaConfig {
        /// The prefix of Shiba's text commands
        pub prefix: String = ">".to_owned(),
        /// Where the command log is posted, `None` leaves logging off
        pub log_channel: Option<ChannelId> = None,
        /// Where each server's confessions are posted, per guild
        pub confession_channels: HashMap<GuildId, ChannelId> = HashMap::from([
            (GuildId::new(447040511681757184), ChannelId::new(932706258102919238)),
        ]),
        /// The channels `>delete` may run in
        pub purge_channels: Vec<ChannelId> = vec![
            ChannelId::new(899925135279132683),
            ChannelId::new(789157458647711785),
            ChannelId::new(791112384924090389),
        ],
    }
}

impl ShibaConfig {
    /// `PREFIX` and `LOG_CHANNEL` from `.env` win over `config.toml`; empty values are ignored.
    pub fn apply_env(&mut self, get: impl Fn(&str) -> Option<String>) {
        let get = |key| {
            get(key)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        if let Some(prefix) = get("PREFIX") {
            self.prefix = prefix;
        }
        match get("LOG_CHANNEL").map(|v| v.parse::<u64>()) {
            Some(Ok(id)) if id != 0 => self.log_channel = Some(ChannelId::new(id)),
            Some(_) => tracing::warn!("LOG_CHANNEL is not a channel id; ignored"),
            None => {}
        }
    }
}

define_config! {
    /// The config of the yt-dlp sidecar, corresponding to the `[ytdlp]` table of `config.toml`
    pub struct YtdlpConfig {
        /// Use nightly builds of yt-dlp
        pub use_nightly: bool = false,
        /// Use the bun that is already in the environment as the yt-dlp JS runtime
        pub use_system_bun: bool = false,
        /// Use the uv that is already in the environment
        pub use_system_uv: bool = false,
        /// The path to the YouTube cookies in Netscape format
        pub cookies_path: Option<String> = None,
        /// How many extractions and downloads the yt-dlp sidecar may run at once, the rest queue up
        pub max_concurrency: u32 = 8,
    }
}

impl TurtoConfig {
    pub fn load(path: impl AsRef<Path>) -> Result<Self, toml::de::Error> {
        let path = path.as_ref();
        let config_str = match std::fs::read_to_string(path) {
            Ok(file) => file,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "failed to open config file, will use default");
                return Ok(Self::default());
            }
        };

        let de = toml::Deserializer::parse(&config_str)?;
        let config: TurtoConfig = serde_ignored::deserialize(de, |attribute| {
            tracing::warn!(
                %attribute,
                "unknown config attribute ignored"
            )
        })?;

        if config.owner.is_none() {
            warn!("The owner of this bot hasn't been set");
        }
        Ok(config)
    }

    pub fn is_owner(&self, user: &UserId) -> bool {
        if let Some(owner) = &self.owner {
            return owner == user;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shiba's settings are the ids the Python bot hardcoded, so a config that says
    /// nothing about `[shiba]` still gets them.
    #[test]
    fn env_overrides_prefix_and_log_channel() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            }
        };
        let mut shiba = ShibaConfig::default();
        shiba.apply_env(env(&[("PREFIX", " ! "), ("LOG_CHANNEL", "123")]));
        assert_eq!(shiba.prefix, "!");
        assert_eq!(shiba.log_channel, Some(ChannelId::new(123)));

        let mut shiba = ShibaConfig::default();
        shiba.apply_env(env(&[("PREFIX", ""), ("LOG_CHANNEL", "abc")]));
        assert_eq!(shiba.prefix, ">", "an empty PREFIX keeps the default");
        assert_eq!(shiba.log_channel, None, "a bad LOG_CHANNEL is ignored");
    }

    #[test]
    fn shiba_defaults_are_shibas_own_settings() {
        let shiba = ShibaConfig::default();

        assert_eq!(shiba.prefix, ">", "the prefix Shiba is called with");
        assert_eq!(
            shiba.log_channel, None,
            "logging is off until a channel is set"
        );
        assert_eq!(
            shiba
                .confession_channels
                .get(&GuildId::new(447040511681757184)),
            Some(&ChannelId::new(932706258102919238)),
            "the confession channel of the known server"
        );
        assert_eq!(
            shiba.purge_channels,
            vec![
                ChannelId::new(899925135279132683),
                ChannelId::new(789157458647711785),
                ChannelId::new(791112384924090389),
            ],
            "the channels `>delete` is allowed in"
        );
    }

    /// A `config.toml` written before Shiba had settings has no `[shiba]` table at all;
    /// failing to load one would cost every other setting too.
    #[test]
    fn a_config_without_shiba_loads() {
        let file = tempfile::NamedTempFile::new().expect("temp file");
        std::fs::write(file.path(), "allow_seek = true\ncommand_delay = 2\n").expect("write");

        let config = TurtoConfig::load(file.path()).expect("a config without [shiba] must load");

        assert_eq!(config.shiba.prefix, ">", "the default prefix still applies");
        assert_eq!(config.command_delay, 2, "the rest of the file still loads");
    }

    /// `config.example.toml` is what a new bot owner copies, so its `[shiba]` table has
    /// to be the same shape the config loads.
    #[test]
    fn the_example_config_carries_the_shiba_table() {
        let config = TurtoConfig::load("config.example.toml").expect("the example config parses");

        assert_eq!(config.shiba.prefix, ">");
        assert_eq!(config.shiba.log_channel, None);
        assert_eq!(config.shiba.purge_channels.len(), 3);
        assert_eq!(
            config
                .shiba
                .confession_channels
                .get(&GuildId::new(447040511681757184)),
            Some(&ChannelId::new(932706258102919238))
        );
    }
}
