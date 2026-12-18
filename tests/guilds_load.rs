//! Loading `guilds.json` must survive bad data in it.
//!
//! `Guilds::load` failing is not a contained error: the caller falls back to an empty
//! map and writes that back over the file at shutdown, so anything that fails the whole
//! deserialization costs every guild its queue, bans and settings.

use turto::models::guild::Guilds;
use turto::models::guild::repeat::RepeatMode;
use turto::ytdl::YouTubeDl;

/// A stored volume outside `0.0..=2.0` -- hand-edited, or written by an older build --
/// is clamped, and the rest of the file loads intact.
#[test]
fn an_out_of_range_stored_volume_is_clamped_without_losing_the_file() {
    let file = tempfile::NamedTempFile::new().expect("temp file");
    std::fs::write(
        file.path(),
        r#"{
            "123456789012345678": {
                "config": {"auto_leave":"On","repeat":false,"volume":500.0,"banned":[]},
                "playlist": []
            },
            "987654321098765432": {
                "config": {
                    "auto_leave":"On","repeat":true,"volume":-0.5,
                    "banned":["111111111111111111"]
                },
                "playlist": []
            }
        }"#,
    )
    .expect("write fixture");

    let guilds = Guilds::load(file.path()).expect("one bad volume must not fail the whole load");

    assert_eq!(guilds.len(), 2, "both guilds must survive the load");
    for entry in guilds.iter() {
        let volume = *entry.config.volume;
        assert!(
            (0.0..=2.0).contains(&volume),
            "stored volume {volume} escaped the valid range"
        );
    }

    let repeat_guild = guilds
        .iter()
        .find(|entry| entry.config.repeat == RepeatMode::Song)
        .expect("the second guild's settings must survive");
    assert_eq!(
        repeat_guild.config.banned.len(),
        1,
        "the ban list must survive alongside the clamped volume"
    );
}

/// A queue file written before the requester field must still load, and one written by
/// the build that knows about it must keep the value.
#[test]
fn a_track_keeps_its_requester_across_save_and_load_without_it_still_loads() {
    let requester = 447040511681757184u64;
    let file = tempfile::NamedTempFile::new().expect("temp file");
    std::fs::write(
        file.path(),
        format!(
            r#"{{
                "123456789012345678": {{
                    "config": {{"auto_leave":"On","repeat":false,"volume":0.5,"banned":[]}},
                    "playlist": [
                        {{"url":"https://youtu.be/old","metadata":null}},
                        {{"url":"https://youtu.be/new","metadata":null,"requester":{requester}}}
                    ]
                }}
            }}"#
        ),
    )
    .expect("write fixture");

    let guilds = Guilds::load(file.path()).expect("a queue file without a requester must load");

    let tracks: Vec<YouTubeDl> = guilds
        .get(&serenity::all::GuildId::new(123456789012345678))
        .expect("the guild must survive the load")
        .playlist
        .iter()
        .cloned()
        .collect();

    assert_eq!(tracks.len(), 2, "both queued songs must survive the load");
    assert_eq!(
        tracks[0].requester(),
        None,
        "a track written without a requester has none"
    );
    assert_eq!(
        tracks[1].requester(),
        Some(serenity::all::UserId::new(requester)),
        "a stored requester must survive the load"
    );

    // Saving the loaded queues and reading them back must keep the requester too.
    let saved = tempfile::NamedTempFile::new().expect("temp file");
    guilds.save(saved.path()).expect("save");

    let reloaded = Guilds::load(saved.path()).expect("a saved queue file must load");
    assert_eq!(
        reloaded
            .get(&serenity::all::GuildId::new(123456789012345678))
            .expect("the guild must survive the save")
            .playlist
            .iter()
            .map(YouTubeDl::requester)
            .collect::<Vec<_>>(),
        vec![None, Some(serenity::all::UserId::new(requester))],
        "the requester must survive a save and load round trip"
    );
}

/// A server file written before the autoplay setting existed must still load, and the
/// setting reads as off rather than failing the whole file.
#[test]
fn a_stored_server_without_autoplay_loads_as_off() {
    let file = tempfile::NamedTempFile::new().expect("temp file");
    std::fs::write(
        file.path(),
        r#"{
            "123456789012345678": {
                "config": {"auto_leave":"On","repeat":false,"volume":0.5,"banned":[]},
                "playlist": []
            }
        }"#,
    )
    .expect("write fixture");

    let guilds = Guilds::load(file.path()).expect("an old server file must load");

    let entry = guilds
        .get(&serenity::all::GuildId::new(123456789012345678))
        .expect("the server must survive the load");

    assert!(
        !entry.config.autoplay,
        "autoplay is off until someone turns it on"
    );
}

/// Repeat was stored as a boolean before the modes existed, and a queue file that fails
/// to load costs a server its whole queue, so `true` has to read as the song mode and
/// `false` as none.
#[test]
fn a_stored_bool_repeat_loads_as_song_or_off() {
    let file = tempfile::NamedTempFile::new().expect("temp file");
    std::fs::write(
        file.path(),
        r#"{
            "123456789012345678": {
                "config": {"auto_leave":"On","repeat":true,"volume":0.5,"banned":[]},
                "playlist": [{ "url":"https://youtu.be/a", "metadata":null }],
                "autoplay": false
            },
            "987654321098765432": {
                "config": {"auto_leave":"On","repeat":false,"volume":0.5,"banned":[]},
                "playlist": []
            }
        }"#,
    )
    .expect("write fixture");

    let guilds = Guilds::load(file.path()).expect("a stored boolean must still load");

    assert_eq!(
        guilds
            .get(&serenity::all::GuildId::new(123456789012345678))
            .expect("the first server must survive the load")
            .config
            .repeat,
        RepeatMode::Song,
        "`repeat: true` was repeating the song"
    );

    assert_eq!(
        guilds
            .get(&serenity::all::GuildId::new(987654321098765432))
            .expect("the second server must survive the load")
            .config
            .repeat,
        RepeatMode::Off,
        "`repeat: false` was repeating nothing"
    );

    // And a server file written without the setting at all still loads.
    let bare = tempfile::NamedTempFile::new().expect("temp file");
    std::fs::write(
        bare.path(),
        r#"{
            "123456789012345678": {
                "config": {"auto_leave":"On","volume":0.5,"banned":[]},
                "playlist": []
            }
        }"#,
    )
    .expect("write fixture");

    assert_eq!(
        Guilds::load(bare.path())
            .expect("a server file without the setting must load")
            .get(&serenity::all::GuildId::new(123456789012345678))
            .expect("the server must survive the load")
            .config
            .repeat,
        RepeatMode::Off,
        "nothing repeats until someone asks for it"
    );
}
