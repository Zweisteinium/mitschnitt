//! Song texts from LRCLIB (lrclib.net), an open database. Opt-in: the song's artist, title, album and length go there.

use std::time::Duration;

use serde_json::Value;

use crate::passive::Track;

/// Time-synced lines (LRC) where LRCLIB has them, else the plain text; nothing for an instrumental or an unknown song.
pub fn find(track: &Track) -> Option<String> {
    let agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(10))).user_agent(crate::echolot::app()).build().new_agent();
    let response = agent
        .get("https://lrclib.net/api/get")
        .query("artist_name", &track.artist)
        .query("track_name", &track.title)
        .query("album_name", &track.album)
        .query("duration", ((track.duration_ms + 500) / 1000).to_string())
        .call();
    let found: Value = match response {
        Ok(mut r) => r.body_mut().read_json().ok()?,
        Err(ureq::Error::StatusCode(404)) => return None,
        Err(e) => {
            crate::log!("lyrics for \"{}\": {e}", track.title);
            return None;
        }
    };
    if found["instrumental"].as_bool() == Some(true) {
        return None;
    }
    ["syncedLyrics", "plainLyrics"].iter().filter_map(|k| found[*k].as_str()).map(str::trim).find(|t| !t.is_empty()).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asks lrclib.net: `cargo test -p mitschnitt-core lyrics -- --ignored`
    #[test]
    #[ignore]
    fn finds_synced_lyrics_and_nothing_for_an_unknown_song() {
        let track = |artist: &str, title: &str, album: &str, duration_ms| Track { title: title.into(), artist: artist.into(), album: album.into(), duration_ms };
        let text = find(&track("Rick Astley", "Never Gonna Give You Up", "Whenever You Need Somebody", 213_573)).expect("lyrics");
        assert!(text.starts_with('['), "synced: {}", &text[..40]);
        assert!(find(&track("Nobody Known", "No Such Song At All", "", 123_000)).is_none());
    }
}
