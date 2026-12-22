//! The radio lookup behind `/radio`: [radio-browser](https://radio-browser.info) lists the
//! stations by name, and the one the bot plays is `url_resolved`, the link a check found
//! working. The station is a live stream, so what comes back here is only a link: playing it
//! is [`crate::ytdl::YouTubeDl::live`], which routes it through ffmpeg.
//!
//! Source needs no key, only a real user agent.

use crate::{
    utils::get_http_client,
    ytdl::query::{Query, classify},
};
use serde_json::Value;
use std::time::Duration;
use url::Url;

/// radio-browser answers for a station name under this path.
const SEARCH_BASE: &str = "https://de1.api.radio-browser.info/json/stations/byname";

/// radio-browser asks for a real user agent, so a bare reqwest client is refused.
const USER_AGENT: &str = "shiba-rs";

/// How many stations one name is answered with, at most: the picker pages through them.
const LIMIT: &str = "100";

/// Ceiling on a whole station lookup. The answer is small, so ten seconds is plenty.
const TIMEOUT: Duration = Duration::from_secs(10);

/// One station worth playing: what it is called, and where it streams from.
#[derive(Debug)]
pub struct Station {
    /// The name radio-browser lists it under.
    pub name: String,
    /// The resolved stream link, which is what plays.
    pub url: String,
}

/// The station search for `name`, [`LIMIT`] stations, the broken ones out and the most clicked
/// first. The name goes into the path, so a name typed with spaces is escaped.
fn search_url(name: &str) -> String {
    let mut url = Url::parse(SEARCH_BASE).expect("the radio-browser search is a valid URL");

    url.path_segments_mut()
        .expect("the search URL has paths to append to")
        .push(name);

    url.query_pairs_mut()
        .append_pair("limit", LIMIT)
        .append_pair("hidebroken", "true")
        .append_pair("order", "clickcount")
        .append_pair("reverse", "true");

    url.into()
}

/// The stations of a radio-browser answer, in the order it ranked them. A station whose
/// stream could not be resolved is left out, since there is nothing to play. Anyone can list
/// a station and the link goes straight to ffmpeg, so only `http(s)` ones are kept.
fn stations(info: &Value) -> Vec<Station> {
    let Some(list) = info.as_array() else {
        tracing::warn!("the radio-browser answer was not a list");
        return Vec::new();
    };

    list.iter().filter_map(station_of).collect()
}

fn station_of(entry: &Value) -> Option<Station> {
    let url = entry
        .get("url_resolved")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|url| matches!(classify(url), Query::Link(_)))?
        .to_owned();

    let name = entry
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(&url)
        .to_owned();

    Some(Station { name, url })
}

/// The stations radio-browser lists for `name`, most clicked first.
pub async fn search(name: &str) -> Result<Vec<Station>, reqwest::Error> {
    let body: Value = get_http_client()
        .get(search_url(name))
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await?
        // A status is not a body: without this an empty answer would read as bad JSON.
        .error_for_status()?
        .json()
        .await?;

    Ok(stations(&body))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `de1.api.radio-browser.info` answered for `byname/vov`, saved as it came.
    const ANSWER: &str = include_str!("../../tests/fixtures/radio_vov.json");

    /// The name search lists the VOV stations, in the order radio-browser ranks them, so
    /// the first one is a real playable stream.
    #[test]
    fn the_stations_come_from_the_saved_answer() {
        let info: serde_json::Value =
            serde_json::from_str(ANSWER).expect("the fixture is the answer");

        let stations = stations(&info);

        assert_eq!(stations.len(), 5);
        assert_eq!(stations[0].name, "VOV1");
        assert_eq!(
            stations[0].url,
            "https://str.vov.gov.vn/vovlive/vov1vov5Vietnamese.sdp_aac/playlist.m3u8"
        );
        assert!(
            stations.iter().any(|station| station.name == "VOV3"),
            "the VOV channels are all there: {:#?}",
            stations
        );
    }

    /// A station whose stream could not be resolved is of no use to the bot.
    #[test]
    fn a_station_without_a_playable_url_is_left_out() {
        let info = serde_json::json!([
            { "name": "Broken", "url": "https://example.com/aac", "url_resolved": null },
            { "name": "Local file", "url_resolved": "file:///etc/passwd" },
            { "name": "Working", "url": "https://example.com/x", "url_resolved": " https://example.com/x.m3u8 " }
        ]);

        let stations = stations(&info);

        assert_eq!(stations.len(), 1);
        assert_eq!(stations[0].name, "Working");
        assert_eq!(stations[0].url, "https://example.com/x.m3u8");
    }

    /// The search is asked of radio-browser by name, a hundred stations, the broken ones out,
    /// the most clicked first.
    #[test]
    fn the_search_url_is_the_one_radio_browser_asks_for() {
        assert_eq!(
            search_url("vov"),
            "https://de1.api.radio-browser.info/json/stations/byname/vov\
             ?limit=100&hidebroken=true&order=clickcount&reverse=true"
        );
    }

    /// A name typed with spaces goes into the path escaped, not into the query.
    #[test]
    fn a_station_name_is_escaped_into_the_path() {
        let url = search_url("vov giao thong");

        assert!(
            url.starts_with("https://de1.api.radio-browser.info/json/stations/byname/"),
            "{url}"
        );
        assert!(url.contains("vov%20giao%20thong"), "{url}");
        assert!(
            url.ends_with("?limit=100&hidebroken=true&order=clickcount&reverse=true"),
            "{url}"
        );
    }
}
