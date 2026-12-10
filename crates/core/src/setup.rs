//! Health checks of everything that affects a bit-exact recording, with one-click fixes where possible.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::Serialize;

pub use crate::platform::os::setup::health;

use crate::profile::Profile;

/// Keys the checks read, and ones seen to change nothing while the checked settings are off (Spotify 1.3.4, 1.3.13). Any
/// other setting is unexpected: Spotify renamed or moved one before (crossfade, 1.3.4), and the checks then read nothing.
const KNOWN_KEYS: &[&str] = &[
    "audio.play_bitrate_enumeration",
    "audio.allow_downgrade",
    "audio.normalize_v2",
    "audio.loudness.environment",
    "audio.device_selected",
    "audio.equalizer_v2",
    "audio.equalizer.low_shelf_gain_v2",
    "audio.equalizer.low_peak_gain_v2",
    "audio.equalizer.low_mid_peak_gain_v2",
    "audio.equalizer.high_mid_peak_gain_v2",
    "audio.equalizer.high_peak_gain_v2",
    "audio.equalizer.high_shelf_gain_v2",
    "audio.crossfade_v2",
    "audio.crossfade.time_v2",
    "audio.automix",
    "audio.gapless_migrated_to_ps",
    "audio.play_bitrate_non_metered_migrated",
    "audio.play_bitrate_non_metered_enumeration",
    "audio.sync_bitrate_enumeration",
];

/// Settings Spotify moves from prefs into its playback-settings store, one by one per account: the marker it then
/// leaves in prefs, the setting's name, and its field in the store (FieldId in the client's
/// playback_settings_esperanto_service.proto, 1.3.13). Normalize's and the equalizer's markers are in 1.3.13 but weren't
/// written yet: moved without them, a missing `normalize_v2` would read as on and pause every run.
const MOVES: &[(&str, &str, u64)] = &[
    ("audio.non_metered_quality_migrated_to_playback_settings", "Streaming quality", 1),
    ("audio.crossfade_migrated_to_ps", "Crossfade", 10),
    ("audio.normalization_migrated_to_ps", "Normalize volume", 12),
    ("audio.equalizer_migrated_to_ps", "Equalizer", 14),
];

/// The store's fields in that schema; another one is new.
const STORE_FIELDS: std::ops::RangeInclusive<u64> = 1..=23;

/// The store's values by field: bools and numbers, `None` for text and gains.
type Store = HashMap<u64, Option<u64>>;

pub fn fix(action: &str, profile: &Profile) -> Result<String, String> {
    match action {
        "spotify_keys" => {
            // Added to: unknown keys come and go with the user's settings, and must not warn again when back.
            let mut noted = noted().unwrap_or_default();
            for (id, _) in changes(&read_prefs(), &read_playback_settings()) {
                if !noted.contains(&id) {
                    noted.push(id);
                }
            }
            note(&noted)?;
            Ok("Noted. Mitschnitt tells you again when Spotify changes its settings.".into())
        }
        _ => crate::platform::os::setup::fix(action, profile),
    }
}

/// What Spotify changed about its settings, by an id to note it under.
enum Change {
    /// A move Mitschnitt follows.
    Moved(&'static str),
    /// Unknown to Mitschnitt, or a move it can't follow.
    Unexpected(String),
}

/// Markers of moves and settings Mitschnitt doesn't know in prefs, and fields it doesn't know in the store. Settings it
/// knows appear and vanish as they're changed (Spotify writes only those off their default): no change of Spotify's.
fn changes(prefs: &str, store: &Store) -> Vec<(String, Change)> {
    let mut out = Vec::new();
    for key in prefs.lines().filter_map(|l| l.split_once('=').map(|(k, _)| k.trim())) {
        if let Some(&(_, name, field)) = MOVES.iter().find(|m| m.0 == key) {
            // No store found (Linux, the Microsoft Store app): the setting's own check asks to look by hand.
            if store.is_empty() {
                continue;
            }
            out.push(match store.get(&field).is_some_and(Option::is_some) {
                true => (key.to_owned(), Change::Moved(name)),
                false => (format!("{key} unreadable"), Change::Unexpected(format!("{name} moved where Mitschnitt can't read it"))),
            });
        } else if (key.starts_with("audio.") || key.contains("_migrated")) && !KNOWN_KEYS.contains(&key) {
            out.push((key.to_owned(), Change::Unexpected(key.to_owned())));
        }
    }
    let mut fields: Vec<u64> = store.keys().copied().filter(|f| !STORE_FIELDS.contains(f)).collect();
    fields.sort_unstable();
    out.extend(fields.into_iter().map(|f| (format!("store field {f}"), Change::Unexpected(format!("a new setting in its settings store (field {f})")))));
    out
}

/// The changes not noted yet: unexpected ones as a warning, else moves as a note.
fn notices(changes: &[(String, Change)], noted: &[String]) -> Option<Check> {
    let (mut unexpected, mut moved) = (Vec::new(), Vec::new());
    for (_, change) in changes.iter().filter(|(id, _)| !noted.contains(id)) {
        match change {
            Change::Moved(name) => moved.push(*name),
            Change::Unexpected(what) => unexpected.push(what.as_str()),
        }
    }
    if !unexpected.is_empty() {
        let detail = format!("Spotify changed its settings ({}): a setting may have moved where Mitschnitt can't read it. Check Spotify's Playback and Audio quality settings.", unexpected.join(", "));
        Some(check("spotify_keys", "Spotify settings", State::Warn, detail, Some("spotify_keys")))
    } else if !moved.is_empty() {
        let detail = format!("Spotify moved {} to a new place in its settings. Mitschnitt knows the new place – nothing to do.", moved.join(", "));
        Some(check("spotify_moved", "Spotify settings", State::Ok, detail, Some("spotify_keys")))
    } else {
        None
    }
}

fn noted_path() -> PathBuf {
    crate::settings::state_dir().join("spotify-settings.json")
}

fn noted() -> Option<Vec<String>> {
    std::fs::read_to_string(noted_path()).ok().map(|json| serde_json::from_str(&json).unwrap_or_default())
}

fn note(ids: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(crate::settings::state_dir()).map_err(|e| e.to_string())?;
    std::fs::write(noted_path(), serde_json::to_string(ids).unwrap_or_default()).map_err(|e| e.to_string())
}

fn read_prefs() -> String {
    spotify_prefs().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ok,
    Warn,
    Bad,
    /// Can't be detected; the user has to check it.
    Check,
}

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub state: State,
    pub detail: String,
    pub fix: Option<&'static str>,
}

pub(crate) fn check(id: &'static str, title: &'static str, state: State, detail: impl Into<String>, fix: Option<&'static str>) -> Check {
    Check { id, title, state, detail: detail.into(), fix }
}

/// Spotify's prefs file and playback-settings store; their keys are undocumented and may change between versions.
pub(crate) fn spotify_checks() -> Vec<Check> {
    let (prefs, store) = (read_prefs(), read_playback_settings());
    let mut out = spotify_settings(&prefs, &store);
    let changes = changes(&prefs, &store);
    // First run: the moves so far are the baseline, the unexpected still show.
    let noted = noted().unwrap_or_else(|| {
        let moves: Vec<String> = changes.iter().filter(|c| matches!(c.1, Change::Moved(_))).map(|c| c.0.clone()).collect();
        let _ = note(&moves);
        moves
    });
    out.extend(notices(&changes, &noted));
    out
}

fn spotify_settings(prefs: &str, store: &Store) -> Vec<Check> {
    let mut out = Vec::new();
    let value = |key: &str| prefs.lines().find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('='))).map(str::to_owned);
    // Spotify moves settings into its playback-settings store one by one, per account, and marks each move in prefs.
    // The store holds defaults for the others too (normalize on while prefs had it off), so it only counts after the
    // move. Err: moved, but not in the store either.
    let read = |key: &str, marker: &str| match value(marker) {
        None => Ok(value(key).and_then(|v| match v.as_str() {
            "true" => Some(1),
            "false" => Some(0),
            n => n.parse().ok(),
        })),
        Some(_) => MOVES.iter().find(|m| m.0 == marker).and_then(|m| store.get(&m.2).copied().flatten()).map(Some).ok_or(()),
    };
    let unreadable = |id, title, place: &str| {
        check(id, title, State::Check, format!("Make sure it is off – Spotify no longer shows it to Mitschnitt. In Spotify: Settings → Playback → {place}."), None)
    };

    // An earlier move within prefs: the old key then stayed at Lossless while Spotify played "Very high" (1.3.13).
    let quality = match value("audio.play_bitrate_non_metered_migrated") {
        Some(_) => "audio.play_bitrate_non_metered_enumeration",
        None => "audio.play_bitrate_enumeration",
    };
    // Lossless is 5 in prefs; in the store 5 as moved there, 6 (HIFI_24) once set again in 1.3.13.
    match read(quality, "audio.non_metered_quality_migrated_to_playback_settings") {
        Ok(Some(q)) if q >= 5 => out.push(check("quality", "Streaming quality", State::Ok, "Lossless", None)),
        Ok(Some(_)) => out.push(check("quality", "Streaming quality", State::Bad, "Not lossless. In Spotify: Settings → Audio quality → Streaming quality → Lossless.", None)),
        _ => out.push(check("quality", "Streaming quality", State::Check, "Set Spotify → Settings → Audio quality → Streaming quality → Lossless.", None)),
    }
    out.push(match value("audio.allow_downgrade").as_deref() {
        Some("false") => check("downgrade", "Auto-adjust quality", State::Ok, "Off", None),
        _ => check("downgrade", "Auto-adjust quality", State::Warn, "Turn off \"Auto adjust quality\" so a slow network can't drop to lossy.", None),
    });
    out.push(match read("audio.normalize_v2", "audio.normalization_migrated_to_ps") {
        Ok(Some(0)) => check("normalize", "Normalize volume", State::Ok, "Off", None),
        Err(()) => unreadable("normalize", "Normalize volume", "Normalize volume"),
        _ => check("normalize", "Normalize volume", State::Bad, "Turn off \"Normalize volume\" – it changes the level of every track.", None),
    });
    if let Some(device) = value("audio.device_selected").and_then(|v| serde_json::from_str::<String>(&v).ok()) {
        let exclusive = serde_json::from_str::<serde_json::Value>(&device).ok().and_then(|d| d["excl"].as_bool()).unwrap_or(false);
        out.push(if exclusive {
            check("exclusive", "Exclusive mode", State::Bad, "On – Spotify bypasses the Windows mixer, nothing can be captured. Turn it off.", None)
        } else {
            check("exclusive", "Exclusive mode", State::Ok, "Off", None)
        });
    }
    // Spotify only writes settings that differ from their default (off).
    out.push(match read("audio.equalizer_v2", "audio.equalizer_migrated_to_ps") {
        Ok(Some(1)) => check("equalizer", "Equalizer", State::Bad, "On – it changes every sample. In Spotify: Settings → Playback → Equalizer.", None),
        Err(()) => unreadable("equalizer", "Equalizer", "Equalizer"),
        _ => check("equalizer", "Equalizer", State::Ok, "Off", None),
    });
    // Echolot runs also notice it in the audio, where the store isn't read.
    out.push(match read("audio.crossfade_v2", "audio.crossfade_migrated_to_ps") {
        Ok(Some(1)) => check("crossfade", "Crossfade", State::Bad, "On – track ends and starts get mixed. In Spotify: Settings → Playback → Crossfade.", None),
        Err(()) => unreadable("crossfade", "Crossfade", "Crossfade"),
        _ => check("crossfade", "Crossfade", State::Ok, "Off", None),
    });
    // On by default: only "off" is written (measured with 1.2.96).
    out.push(match value("audio.automix").as_deref() {
        Some("false") => check("automix", "Automix", State::Ok, "Off", None),
        _ => check("automix", "Automix", State::Warn, "On – it can blend song transitions. In Spotify: Settings → Playback → Automix.", None),
    });
    out
}

/// Spotify's playback-settings store (1.3.13): `device_settings` for this PC, `user_settings` for the account. Found on
/// Windows only so far; elsewhere a moved setting shows as unreadable.
fn read_playback_settings() -> Store {
    let dir = std::env::var_os("LOCALAPPDATA").filter(|_| cfg!(windows)).map(|a| PathBuf::from(a).join("Spotify"));
    dir.into_iter()
        .flat_map(|d| ["device_settings", "user_settings"].map(|f| d.join(f)))
        .filter_map(|p| std::fs::read(p).ok())
        .flat_map(|b| playback_settings(&b))
        .collect()
}

/// Each entry holds a key (device or account), the field number and its value, as protobuf.
fn playback_settings(bytes: &[u8]) -> Store {
    proto(bytes)
        .filter_map(|(n, w)| match (n, w) {
            (1, Wire::Bytes(entry)) => Some(entry),
            _ => None,
        })
        .filter_map(|entry| {
            let (mut field, mut value) = (None, None);
            for (n, w) in proto(entry) {
                match (n, w) {
                    (2, Wire::Varint(f)) => field = Some(f),
                    // FieldValue: 2 a bool, 3 a number.
                    (3, Wire::Bytes(v)) => {
                        value = proto(v).find_map(|(n, w)| match (n, w) {
                            (2 | 3, Wire::Varint(x)) => Some(x),
                            _ => None,
                        })
                    }
                    _ => {}
                }
            }
            Some((field?, value))
        })
        .collect()
}

enum Wire<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

/// The fields of a protobuf message, up to the first that can't be read.
fn proto<'a>(mut b: &'a [u8]) -> impl Iterator<Item = (u64, Wire<'a>)> {
    std::iter::from_fn(move || {
        let key = varint(&mut b)?;
        let wire = match key & 7 {
            0 => Wire::Varint(varint(&mut b)?),
            2 => {
                let len = usize::try_from(varint(&mut b)?).ok()?;
                let (bytes, rest) = b.split_at_checked(len)?;
                b = rest;
                Wire::Bytes(bytes)
            }
            // A float (the equalizer's gains).
            5 => {
                b = b.get(4..)?;
                Wire::Bytes(&[])
            }
            _ => return None,
        };
        Some((key >> 3, wire))
    })
}

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = b.split_first()?;
        *b = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// The most recently used `prefs` of the Spotify desktop app.
fn spotify_prefs() -> Option<PathBuf> {
    #[cfg(windows)]
    let roots = [
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Spotify").join("Users")),
        std::env::var_os("LOCALAPPDATA").map(|a| PathBuf::from(a).join(r"Packages\SpotifyAB.SpotifyMusic_zpdnekdrzrea0\LocalState\Spotify\Users")),
    ];
    // Native package, Flatpak, Snap.
    #[cfg(not(windows))]
    let roots = [
        dirs::config_dir().map(|c| c.join("spotify/Users")),
        dirs::home_dir().map(|h| h.join(".var/app/com.spotify.Client/config/spotify/Users")),
        dirs::home_dir().map(|h| h.join("snap/spotify/current/.config/spotify/Users")),
    ];
    roots
        .into_iter()
        .flatten()
        .filter_map(|root| std::fs::read_dir(root).ok())
        .flatten()
        .flatten()
        .map(|e| e.path().join("prefs"))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}


#[cfg(test)]
mod tests {
    #[test]
    fn spotifys_known_moves_are_a_note_anything_else_a_warning_each_shown_once() {
        use super::{Change, HashMap, State, changes, notices};
        let store = HashMap::from([(1, Some(5)), (10, Some(0)), (24, Some(1))]);
        let prefs = "audio.normalize_v2=false\naudio.crossfade.time_v2=6000\nconnect.dial_devices=\"[]\"\naudio.crossfade_migrated_to_ps=true\n\
            audio.non_metered_quality_migrated_to_playback_settings=true\naudio.normalization_migrated_to_ps=true\naudio.loudness_v3=true\n\
            ui.track_notifications_migrated_to_ps=true\n";
        let found = changes(prefs, &store);
        let ids: Vec<&str> = found.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(ids, [
            "audio.crossfade_migrated_to_ps",
            "audio.non_metered_quality_migrated_to_playback_settings",
            "audio.normalization_migrated_to_ps unreadable",
            "audio.loudness_v3",
            "ui.track_notifications_migrated_to_ps",
            "store field 24",
        ]);

        let warning = notices(&found, &[]).unwrap();
        assert_eq!((warning.id, warning.state), ("spotify_keys", State::Warn));
        assert!(["Normalize volume moved where", "audio.loudness_v3", "field 24"].iter().all(|w| warning.detail.contains(w)), "{}", warning.detail);
        let unexpected: Vec<String> = found.iter().filter(|c| matches!(c.1, Change::Unexpected(_))).map(|c| c.0.clone()).collect();
        let note = notices(&found, &unexpected).unwrap();
        assert_eq!((note.id, note.state), ("spotify_moved", State::Ok));
        assert!(note.detail.contains("Crossfade, Streaming quality"), "{}", note.detail);
        let all: Vec<String> = found.iter().map(|c| c.0.clone()).collect();
        assert!(notices(&found, &all).is_none());
        // Without a store (Linux) the moved setting's own check asks to look, no card.
        assert!(changes("audio.crossfade_migrated_to_ps=true\n", &HashMap::new()).is_empty());
    }

    #[test]
    fn a_setting_counts_from_spotifys_store_only_once_moved_there() {
        use super::{HashMap, State, playback_settings, spotify_settings};
        // As Spotify 1.3.13 wrote them: crossfade off and 8 s for the account; Lossless, normalize on (its default while
        // prefs had it off) and an equalizer gain for this PC.
        let user = b"\x0a\x0a\x0a\x02\x0a\x00\x10\x0a\x1a\x02\x10\x00\x0a\x0b\x0a\x02\x0a\x00\x10\x0b\x1a\x03\x18\xc0\x3e";
        let device = b"\x0a\x0b\x0a\x03\x1a\x01x\x10\x01\x1a\x02\x18\x05\x0a\x0b\x0a\x03\x1a\x01x\x10\x0c\x1a\x02\x10\x01\x0a\x0e\x0a\x03\x1a\x01x\x10\x0f\x1a\x05\x25\0\0\0\0";
        let store: HashMap<u64, Option<u64>> = [&user[..], &device[..]].into_iter().flat_map(playback_settings).collect();
        assert_eq!(store, HashMap::from([(10, Some(0)), (11, Some(8000)), (1, Some(5)), (12, Some(1)), (15, None)]));

        let state = |prefs: &str, id: &str| spotify_settings(prefs, &store).into_iter().find(|c| c.id == id).unwrap().state;
        let prefs = "audio.play_bitrate_enumeration=4\naudio.normalize_v2=false\n";
        assert_eq!(state(prefs, "quality"), State::Bad);
        assert_eq!(state(prefs, "normalize"), State::Ok);
        let renamed = "audio.play_bitrate_enumeration=5\naudio.play_bitrate_non_metered_migrated=true\naudio.play_bitrate_non_metered_enumeration=4\n";
        assert_eq!(state(renamed, "quality"), State::Bad);
        let moved = format!("{prefs}audio.non_metered_quality_migrated_to_playback_settings=true\naudio.normalization_migrated_to_ps=true\naudio.crossfade_migrated_to_ps=true\naudio.equalizer_migrated_to_ps=true\n");
        assert_eq!(state(&moved, "quality"), State::Ok);
        assert_eq!(state(&moved, "normalize"), State::Bad);
        assert_eq!(state(&moved, "crossfade"), State::Ok);
        assert_eq!(state(&moved, "equalizer"), State::Check);
    }
}
