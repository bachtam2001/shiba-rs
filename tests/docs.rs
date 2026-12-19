//! What the instruction files have to promise: `.env.example` lists every variable the
//! bot reads and holds no values of its own, and the README tells a new owner where the
//! prefix comes from and which music command replaced which old one.

use std::path::Path;

/// Read a file from the repository root. Tests run with the manifest directory as the
/// working directory, but `env!` keeps it working from anywhere.
fn read(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("{} could not be read: {err}", path.display()))
}

/// Every variable the bot reads is present in `.env.example`, as `NAME=` on its own line.
#[test]
fn the_env_example_lists_every_variable() {
    let env_example = read(".env.example");

    for name in [
        "DISCORD_TOKEN",
        "PREFIX",
        "LOG_CHANNEL",
        "REDDIT_CLIENT_ID",
        "REDDIT_CLIENT_SECRET",
        "TENOR_API_KEY",
        "DATABASE_URL",
    ] {
        assert!(
            env_example
                .lines()
                .any(|line| line.trim_end() == format!("{name}=")),
            "{name} is missing from .env.example"
        );
    }
}

/// The example file is committed, so it carries no token, channel id or key of its own.
#[test]
fn the_env_example_carries_no_values() {
    for line in read(".env.example").lines() {
        let line = line.trim_end();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        let (name, value) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("`{line}` is neither a comment nor `NAME=value`"));

        assert!(
            value.trim().is_empty(),
            "`{name}` still has the value `{}`, no real token or id may be committed",
            value.trim()
        );
    }
}

/// The prefix is not hardcoded: it comes from `PREFIX` in `.env`, and the README says so.
#[test]
fn the_readme_names_where_the_prefix_comes_from() {
    let readme = read("README.md");

    assert!(
        readme.contains("PREFIX"),
        "the README must say the prefix comes from PREFIX"
    );
    assert!(
        readme.contains(".env"),
        "the README must point at the .env file"
    );
    assert!(
        readme.contains(">"),
        "the README must give the default prefix"
    );
}

/// The data is stored in SQLite: the README has to say where the file is and which
/// variable moves it, so a backup is a copy of that one file.
#[test]
fn the_readme_names_where_the_data_is_stored() {
    let readme = read("README.md");

    assert!(
        readme.contains("DATABASE_URL"),
        "the README must name DATABASE_URL"
    );
    assert!(
        readme.contains("shiba.db"),
        "the README must name the database file"
    );
    assert!(
        read(".gitignore").contains("*.db"),
        "the database file must not be committed"
    );
}

/// A setup guide, and the mapping from the old Shiba music commands to the new names.
#[test]
fn the_readme_covers_setup_and_the_old_music_names() {
    let readme = read("README.md");
    let lower = readme.to_lowercase();

    // The intent is written the way the Developer Portal spells it, so compare loosely.
    assert!(
        lower.contains("message content"),
        "the README must tell the owner to turn on the Message Content Intent"
    );

    for expected in [
        "config.toml",
        "/play",
        "/playwhat",
        "/repeat",
        "/playlist",
        "/join",
        "p",
        "loop",
        "queue",
        "summon",
    ] {
        assert!(
            readme.contains(expected),
            "the README is missing `{expected}`"
        );
    }
}

/// The instructions do not hardcode the prefix: a server whose prefix is `!` must not be told
/// `>loop`.
#[test]
fn the_help_files_name_no_command_with_a_hardcoded_prefix() {
    for file in ["assets/help.vi.toml", "help.example.toml"] {
        let text = read(file);

        assert!(
            !text.contains("`>"),
            "{file} names a command with Shiba's own default prefix in it"
        );
    }
}

/// The container carries `ffmpeg`, and the database is a directory that is mounted, so its
/// WAL files land beside it instead of a single file bind mount.
#[test]
fn the_container_carries_ffmpeg_and_mounts_a_data_directory() {
    let dockerfile = read("Dockerfile");
    assert!(
        dockerfile.contains("ffmpeg"),
        "the runtime image must carry ffmpeg, for /filter"
    );

    let compose = read("docker-compose.yml");
    assert!(
        compose.contains("env_file"),
        "the compose file must read every variable from .env"
    );
    assert!(
        compose.contains("./data:/app/data"),
        "the compose file must mount a data directory"
    );
    assert!(
        compose.contains("/app/data/shiba.db"),
        "the database must live inside the mounted directory"
    );
    assert!(
        !compose.contains("./shiba.db:/app/shiba.db"),
        "a single-file mount leaves the WAL files behind"
    );

    let readme = read("README.md");
    assert!(
        readme.contains("./data:/app/data") || readme.contains("/data:/app/data"),
        "the README must mount a data directory"
    );
    assert!(
        readme.contains("docker compose"),
        "the README must show the compose way to run it"
    );
}
