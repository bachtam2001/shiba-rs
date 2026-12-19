use super::Template;
use strum::{AsRefStr, EnumCount, EnumIter, EnumString};

#[derive(Debug, Clone, Copy, AsRefStr, EnumString, EnumCount, EnumIter, Hash, PartialEq, Eq)]
#[strum(serialize_all = "snake_case")]
pub enum TemplateName {
    NotPlaying,
    UserNotInVoiceChannel,
    VoiceChannelNotFound,
    BotNotInVoiceChannel,
    DifferentVoiceChannel,
    Play,
    Pause,
    Skip,
    SkipSuccess,
    Stop,
    Join,
    Leave,
    Queue,
    Remove,
    RemoveAll,
    InvalidRemoveIndex,
    UrlNotFound,
    InvalidUrl,
    Volume,
    ToggleAutoleave,
    SeekSuccess,
    InvalidSeek,
    SeekNotAllow,
    BackwardSeekNotAllow,
    SeekNotLongEnough,
    AdministratorOnly,
    UserGotBanned,
    UserAlreadyBanned,
    UserGotUnbanned,
    UserNotBanned,
    BannedUserRepsonse,
    EmptyPlaylist,
    Shuffle,
    ToggleRepeat,
    ToggleAutoplay,
    InvalidPlaylistPage,
    RemoveMany,
    InvalidRemoveRange,
    SkipVote,
    AlreadyVoted,
    Live,
    NoFfmpeg,
    LiveSeek,
    MoveSuccess,
    InvalidMoveRange,
    NoHistory,
    GrabDmClosed,
    LyricsNotFound,
    LiveLyrics,
    LyricsCut,
    NextUp,
    NothingToRemove,
    SwapSuccess,
    Reversed,
}

impl TemplateName {
    pub fn default_template(&self) -> Template {
        use TemplateName::*;
        match self {
            NotPlaying => Template::parse("Not playing now."),
            UserNotInVoiceChannel => Template::parse("You are not in a voice channel."),
            VoiceChannelNotFound => {
                Template::parse("There is no voice channel called `{voice_channel}`.")
            }
            BotNotInVoiceChannel => Template::parse("turto is not in a voice channel."),
            DifferentVoiceChannel => Template::parse("You are not in {bot_voice_channel}"),
            Play => Template::parse("▶️ {title}"),
            Pause => Template::parse("⏸️ {title}"),
            Skip => Template::parse("⏭️ {title}"),
            SkipSuccess => Template::parse("⏭️✅"),
            Stop => Template::parse("⏹️ {title}"),
            Join => Template::parse("{voice_channel}⬅️🐢"),
            Leave => Template::parse("⬅️🐢{voice_channel}"),
            Queue => Template::parse("✅ {title}"),
            Remove => Template::parse("❎ {title}"),
            RemoveAll => Template::parse("The playlist has been cleared."),
            InvalidRemoveIndex => {
                Template::parse("Please enter a number or range between 1 and {playlist_length}.")
            }
            UrlNotFound => Template::parse("Can't find `{url}`"),
            InvalidUrl => Template::parse("Please provide a valid url."),
            Volume => Template::parse("🔊{volume}"),
            ToggleAutoleave => Template::parse("Autoleave: `{autoleave_status}`"),
            SeekSuccess => Template::parse("⏩✅"),
            InvalidSeek => Template::parse(
                "Please enter a number between 0 and the seek limitation {seek_limit}.",
            ),
            SeekNotAllow => Template::parse("Seeking is not allow."),
            BackwardSeekNotAllow => Template::parse("Backward seeking is not allowed."),
            SeekNotLongEnough => Template::parse("`{title}` is only {length} seconds long."),
            AdministratorOnly => {
                Template::parse("This command can only be invoked by an adminstrator.")
            }
            UserGotBanned => Template::parse("{user} has been banned."),
            UserAlreadyBanned => Template::parse("{user} had already been banned."),
            UserGotUnbanned => Template::parse("{user} has been unbanned."),
            UserNotBanned => Template::parse("{user} hasn't been banned yet."),
            BannedUserRepsonse => {
                Template::parse("You are not allow to invoke any command because you are banned.")
            }
            EmptyPlaylist => Template::parse("The playlist is empty."),
            Shuffle => Template::parse("🔀✅"),
            ToggleRepeat => Template::parse("🔂{repeat_status}"),
            ToggleAutoplay => Template::parse("Autoplay: `{autoplay_status}`"),
            InvalidPlaylistPage => Template::parse("There's only {total_pages} in the playlist."),
            RemoveMany => Template::parse("🗑️{removed_number}"),
            InvalidRemoveRange => {
                Template::parse("Unable to remove from {from} to {to} in playlist")
            }
            SkipVote => Template::parse("Đã vote skip, số vote hiện tại: **{votes}/{needed}**"),
            AlreadyVoted => Template::parse("Bạn đã vote skip bài hát này rồi."),
            Live => Template::parse("🔴 LIVE"),
            NoFfmpeg => Template::parse("Live playback needs ffmpeg installed."),
            LiveSeek => Template::parse("This is a live stream, so there is nothing to seek."),
            MoveSuccess => Template::parse("Moved {title} from {from} to {to} in the playlist."),
            InvalidMoveRange => Template::parse(
                "There are only {length} items in the playlist, so {from} to {to} cannot be moved.",
            ),
            NoHistory => {
                Template::parse("Nothing has been played yet, so there is no previous song.")
            }
            GrabDmClosed => {
                Template::parse("Direct messages are closed, so the link could not be sent.")
            }
            LyricsNotFound => Template::parse("No lyrics were found for `{query}`."),
            LiveLyrics => Template::parse("This is a live stream, so it has no lyrics."),
            LyricsCut => Template::parse(
                "The lyrics are longer than three messages, so only the first part is shown.",
            ),
            NextUp => Template::parse("Next up: {title}"),
            NothingToRemove => Template::parse("There was nothing in the queue to remove."),
            SwapSuccess => Template::parse("Swapped {from} and {to} in the playlist."),
            Reversed => Template::parse("🔃 The playlist has been turned around."),
        }
    }
}
