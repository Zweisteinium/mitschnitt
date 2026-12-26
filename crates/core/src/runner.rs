//! Plays queued songs one after another and records each: open the link, check the right song plays, let
//! [`crate::passive`] record it, pause at the exact end (or the album plays on), and leave a gap of silence before
//! the next one so every song gets a clean start. Anything the runner didn't cause means the user took over.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::passive::{Event, Media, Reason, Track};

pub(crate) const GAP: Duration = Duration::from_millis(1_200);
const START_TIMEOUT: Duration = Duration::from_secs(12);
/// The player may still be launching.
const FIRST_START_TIMEOUT: Duration = Duration::from_secs(25);
const CORRECTION_TIMEOUT: Duration = Duration::from_secs(4);
/// The right song plays but no recording starts: no sound reaches this PC (Spotify Connect).
const SOUND_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_START_POSITION_MS: i64 = 3_000;
/// Play once the seek to 0:00 shows, or after `SEEK_WAIT`: seek and play at once resumed where it was for a moment.
pub(crate) const SEEKED_MS: i64 = 1_000;
pub(crate) const SEEK_WAIT: Duration = Duration::from_secs(1);
/// A new song may briefly show the previous position.
const POSITION_SETTLE: Duration = Duration::from_millis(1_500);
const LENGTH_TOLERANCE_MS: u64 = 2_000;
/// Spotify sometimes says "playing" at 0:00, silent, and ignores Pause: 6 times it recovered after 13 to 22 s, twice
/// (16 Nov, 23 Dec) not for minutes and hours. It was gone with a new Spotify process.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);
const PAUSE_AGAIN: Duration = Duration::from_secs(10);
/// From the link to playing (Windows, 220 starts, 14 to 19 Oct): mostly under 3 s, single ones up to 6.9 s. Two or more
/// in a row at 6 s or more (up to 16.9 s) came in four phases only, which held 4 of the 6 clusters of failed starts.
/// Cause unknown: the last phase began after Spotify sat idle for 75 min, 2.3 h after it was started. With the screen
/// locked the median was 6.4 s (7 links, 20 Oct), unlocked 1.9 s (45).
const SLOW_START: Duration = Duration::from_secs(6);
/// An album may start one track off: next, then back past the original to the previous one.
const CORRECTIONS: [Action; 3] = [Action::Next, Action::Previous, Action::Previous];
pub const NOT_STARTED: &str = "Spotify didn't start it";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Job {
    /// Echolot's item id (`None` for an exported list).
    pub id: Option<u64>,
    /// `spotify:track:<id>`
    pub uri: String,
    pub artist: String,
    pub artists: Vec<String>,
    pub title: String,
    pub album: String,
    pub duration_ms: u64,
    pub isrc: String,
}

impl Job {
    pub fn track_id(&self) -> &str {
        self.uri.rsplit(':').next().unwrap_or_default()
    }

    pub fn play_uri(&self) -> String {
        format!("{}:play", self.uri.trim_end_matches(":play"))
    }

    pub fn label(&self) -> String {
        format!("{} - {}", self.artist, self.title)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Open the job's link (starts the player if needed).
    Open,
    Play,
    Pause,
    Next,
    Previous,
    /// Back to 0:00.
    Restart,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// `note` explains anything not bit-exact (the player's fade-in, a lossy stream).
    Recorded { file: PathBuf, note: Option<String> },
    WrongSong { detail: String },
    /// The user stopped the run: the player is theirs again.
    TookOver { detail: String },
    /// Buffering, a glitch, no clean start, a pause or skip twice: worth another try.
    Stalled { detail: String },
    Failed { detail: String },
    /// The right song plays but no sound reaches this PC.
    NoSound,
    /// Spotify hangs and ignores Pause: every song would fail the same way.
    Stuck,
    /// Spotify's crossfade or its volume below maximum: not the song's fault, and every song would fail the same way.
    Setting { reason: Reason },
    Skipped,
}

/// What became of a finished recording, reported by its writer.
#[derive(Debug, Clone, PartialEq)]
pub enum Written {
    Saved { file: PathBuf, note: Option<String> },
    /// Damaged: never uploaded, worth another try.
    Corrupt { detail: String },
    Failed { error: String },
}

#[derive(Debug)]
enum Stage {
    Idle { since: Instant },
    /// Something else played: paused, the song opens once the player shows it.
    Waiting { job: Job, since: Instant, paused: Instant, retried: bool },
    /// Waiting for the player to show the song. `late`: since when it shows a position beyond the start.
    Starting { job: Job, at: Instant, timeout: Duration, corrections: usize, wrong: Option<Track>, retried: bool, rewound: bool, late: Option<Instant> },
    Playing { job: Job, at: Instant, retried: bool },
    Recording { job: Job, retried: bool },
    Writing { job: Job, retried: bool },
    /// Back to 0:00 after the gap, then play: opening the link again would only resume the song.
    Rewind { job: Job, since: Instant, retried: bool, seeked: bool },
}

pub struct Runner {
    stage: Stage,
    first: bool,
    done: Vec<(Job, Outcome)>,
    slow_starts: u32,
}

impl Runner {
    pub fn new(now: Instant) -> Runner {
        Runner { stage: Stage::Idle { since: now }, first: true, done: Vec::new(), slow_starts: 0 }
    }

    pub fn ready(&self, now: Instant) -> bool {
        matches!(self.stage, Stage::Idle { since } if now >= since + GAP)
    }

    pub fn job(&self) -> Option<&Job> {
        match &self.stage {
            Stage::Idle { .. } => None,
            Stage::Waiting { job, .. } | Stage::Starting { job, .. } | Stage::Playing { job, .. } | Stage::Recording { job, .. } | Stage::Writing { job, .. } | Stage::Rewind { job, .. } => Some(job),
        }
    }

    pub fn stage(&self) -> &'static str {
        match self.stage {
            Stage::Idle { .. } => "Idle",
            Stage::Waiting { .. } => "Waiting",
            Stage::Starting { .. } => "Starting",
            Stage::Playing { .. } => "Playing",
            Stage::Recording { .. } => "Recording",
            Stage::Writing { .. } => "Writing",
            Stage::Rewind { .. } => "Rewind",
        }
    }

    pub fn recording(&self) -> bool {
        matches!(self.stage, Stage::Recording { .. })
    }

    pub fn lagging(&self) -> bool {
        self.slow_starts >= 2
    }

    pub fn writing(&self) -> bool {
        matches!(self.stage, Stage::Writing { .. })
    }

    /// `media`: what the player shows now. A run has the player: whatever plays is paused.
    pub fn assign(&mut self, job: Job, now: Instant, media: &Media) -> Vec<Action> {
        if media.playing {
            return self.wait(job, false, now);
        }
        self.open(job, now, media, false)
    }

    fn wait(&mut self, job: Job, retried: bool, now: Instant) -> Vec<Action> {
        self.stage = Stage::Waiting { job, since: now, paused: now, retried };
        vec![Action::Pause]
    }

    fn open(&mut self, job: Job, now: Instant, media: &Media, retried: bool) -> Vec<Action> {
        let timeout = if self.first { FIRST_START_TIMEOUT } else { START_TIMEOUT };
        self.first = false;
        // Already loaded: its link would resume it, faded in over 10 ms. From 0:00 with Play it starts bit-exact.
        if media.track.as_ref().is_some_and(|t| matches(&job, t).is_ok()) {
            self.stage = Stage::Rewind { job, since: now, retried, seeked: true };
            return vec![Action::Restart];
        }
        self.stage = Stage::Starting { job, at: now, timeout, corrections: 0, wrong: None, retried, rewound: false, late: None };
        vec![Action::Open]
    }

    pub fn take_done(&mut self) -> Vec<(Job, Outcome)> {
        std::mem::take(&mut self.done)
    }

    /// Gives up the current job (the engine stops); a song being written is left to its writer.
    pub fn abort(&mut self, now: Instant, outcome: Outcome) -> Vec<Action> {
        match self.job().cloned() {
            Some(job) if !self.writing() => self.finish(job, outcome, now, true),
            _ => Vec::new(),
        }
    }

    fn finish(&mut self, job: Job, outcome: Outcome, now: Instant, pause: bool) -> Vec<Action> {
        crate::log!("outcome {}: {outcome:?} in {}", job.label(), self.stage());
        self.done.push((job, outcome));
        self.stage = Stage::Idle { since: now };
        if pause { vec![Action::Pause] } else { Vec::new() }
    }

    /// A media snapshot (10x per second).
    pub fn tick(&mut self, now: Instant, media: &Media) -> Vec<Action> {
        match &mut self.stage {
            Stage::Idle { .. } | Stage::Writing { .. } | Stage::Recording { .. } => Vec::new(),
            Stage::Waiting { job, since, paused, retried } => {
                if !media.playing {
                    let (job, retried) = (job.clone(), *retried);
                    return self.open(job, now, media, retried);
                }
                if now.duration_since(*since) >= BUSY_TIMEOUT {
                    let job = job.clone();
                    return self.finish(job, Outcome::Stuck, now, true);
                }
                if now.duration_since(*paused) >= PAUSE_AGAIN {
                    *paused = now;
                    return vec![Action::Pause];
                }
                Vec::new()
            }
            Stage::Rewind { job, since, retried, seeked } => {
                if !*seeked {
                    if now < *since + GAP {
                        return Vec::new();
                    }
                    // The pause at the end may fall into Spotify's pause before the repeat and not hold (16 Dec): the
                    // playing song restarted then had no silence before it.
                    if media.playing {
                        let (job, retried) = (job.clone(), *retried);
                        return self.wait(job, retried, now);
                    }
                    // Windows plays on into the next song after the end: 0:00 would be that one's.
                    if media.track.as_ref().is_some_and(|t| matches(job, t).is_err()) {
                        let (job, retried) = (job.clone(), *retried);
                        return self.open(job, now, media, retried);
                    }
                    (*since, *seeked) = (now, true);
                    return vec![Action::Restart];
                }
                if media.position_ms > SEEKED_MS && now < *since + SEEK_WAIT {
                    return Vec::new();
                }
                let (job, retried) = (job.clone(), *retried);
                self.stage = Stage::Starting { job, at: now, timeout: START_TIMEOUT, corrections: 0, wrong: None, retried, rewound: true, late: None };
                vec![Action::Play]
            }
            Stage::Playing { job, at, retried } => {
                // Paused before the recording began (a key reached the player while it had the focus): once more.
                if !media.playing && media.track.is_some() {
                    let (job, retried) = (job.clone(), *retried);
                    if !retried {
                        self.stage = Stage::Rewind { job, since: now, retried: true, seeked: false };
                        return Vec::new();
                    }
                    return self.finish(job, Outcome::Stalled { detail: Reason::Paused.message().into() }, now, true);
                }
                if now.duration_since(*at) < SOUND_TIMEOUT {
                    return Vec::new();
                }
                let job = job.clone();
                self.finish(job, Outcome::NoSound, now, true)
            }
            Stage::Starting { job, at, timeout, corrections, wrong, retried, rewound, late } => {
                // The link may only load the song, paused at 0:00 (11 in a row on 27 Nov) or where it was
                // left (9.7 s): waiting ran into the timeout. Play from 0:00 instead.
                let loaded = !media.playing && media.track.as_ref().is_some_and(|t| matches(job, t).is_ok());
                if loaded && !*rewound {
                    if now.duration_since(*late.get_or_insert(now)) < POSITION_SETTLE {
                        return Vec::new();
                    }
                    let (job, retried) = (job.clone(), *retried);
                    self.stage = Stage::Rewind { job, since: now, retried, seeked: false };
                    // Seen: it started on its own 0.6 s later.
                    return vec![Action::Pause];
                }
                // Windows showed the new title with the previous song's length (seen twice).
                let showing = media.track.as_ref().filter(|t| media.playing && (matches(job, t).is_ok() || !same_title(job, t)));
                let Some(track) = showing.filter(|t| wrong.as_ref() != Some(*t)) else {
                    if now.duration_since(*at) < if wrong.is_some() { CORRECTION_TIMEOUT } else { *timeout } {
                        return Vec::new();
                    }
                    let job = job.clone();
                    // A correction that didn't change the song counts as another wrong song.
                    if let Some(w) = wrong.clone() {
                        return self.correct(job, w, now);
                    }
                    return self.finish(job, Outcome::Failed { detail: NOT_STARTED.into() }, now, true);
                };
                if media.position_ms > MAX_START_POSITION_MS && wrong.is_none() && *corrections == 0 {
                    // Beyond the start for longer than a stale position lasts: the player resumed the song somewhere.
                    // The right song is put back to the start, once.
                    if now.duration_since(*late.get_or_insert(now)) < POSITION_SETTLE {
                        return Vec::new();
                    }
                    if matches(job, track).is_ok() && !*rewound {
                        let (job, retried) = (job.clone(), *retried);
                        self.stage = Stage::Rewind { job, since: now, retried, seeked: false };
                        return vec![Action::Pause];
                    }
                    if now.duration_since(*at) < *timeout {
                        return Vec::new();
                    }
                    let job = job.clone();
                    return self.finish(job, Outcome::Failed { detail: format!("started at {} s", media.position_ms / 1000) }, now, true);
                }
                *late = None;
                if matches(job, track).is_ok() {
                    if *corrections > 0 && !*rewound {
                        let (job, retried) = (job.clone(), *retried);
                        return self.start_over(job, retried, now);
                    }
                    if *timeout == START_TIMEOUT && *corrections == 0 && !*rewound {
                        self.slow_starts = if now.duration_since(*at) >= SLOW_START { self.slow_starts + 1 } else { 0 };
                    }
                    let (job, retried) = (job.clone(), *retried);
                    self.stage = Stage::Playing { job, at: now, retried };
                    return Vec::new();
                }
                let (job, track) = (job.clone(), track.clone());
                self.correct(job, track, now)
            }
        }
    }

    /// Found with Next/Previous: Spotify blends a skip into the song's first 0.1 s (Bryan Adams, 9 Nov, twice). From
    /// 0:00 with Play, like a song already loaded, it starts bit-exact.
    fn start_over(&mut self, job: Job, retried: bool, now: Instant) -> Vec<Action> {
        self.stage = Stage::Rewind { job, since: now, retried, seeked: false };
        vec![Action::Pause]
    }

    fn correct(&mut self, job: Job, wrong: Track, now: Instant) -> Vec<Action> {
        let Stage::Starting { corrections, retried, rewound, .. } = self.stage else { return Vec::new() };
        match CORRECTIONS.get(corrections) {
            Some(&action) => {
                self.stage = Stage::Starting { job, at: now, timeout: START_TIMEOUT, corrections: corrections + 1, wrong: Some(wrong), retried, rewound, late: None };
                vec![action]
            }
            None => {
                let detail = format!("\"{} – {}\" played instead, also after going back and forward", wrong.artist, wrong.title);
                self.finish(job, Outcome::WrongSong { detail }, now, true)
            }
        }
    }

    pub fn event(&mut self, now: Instant, event: &Event) -> Vec<Action> {
        match event {
            Event::Started(track) => {
                if let Stage::Starting { job, retried, corrections: 1.., rewound: false, .. } = &self.stage
                    && matches(job, track).is_ok()
                {
                    let (job, retried) = (job.clone(), *retried);
                    return self.start_over(job, retried, now);
                }
                if let Stage::Starting { job, retried, .. } | Stage::Playing { job, retried, .. } = &self.stage
                    && matches(job, track).is_ok()
                {
                    self.stage = Stage::Recording { job: job.clone(), retried: *retried };
                }
                Vec::new()
            }
            Event::Dropped { track, reason } => {
                let (job, retried) = match &self.stage {
                    Stage::Recording { job, retried, .. } if matches(job, track).is_ok() => (job.clone(), *retried),
                    // Before the recording: only a start that can never be clean ends the job. It comes 5 s after the
                    // song showed (passive's wait), so no time limit: a late start (Spotify played 3 to 7 s after the
                    // link, and showed it only 0.5 to 2.5 s in) is loaded by then and starts cleanly from 0:00.
                    Stage::Playing { job, retried, .. } if matches(job, track).is_ok() && matches!(reason, Reason::MidTrack | Reason::NoCleanStart) => (job.clone(), *retried),
                    _ => return Vec::new(),
                };
                let detail = reason.message().to_owned();
                let outcome = match reason {
                    Reason::Crossfade | Reason::PlayerVolume => Outcome::Setting { reason: *reason },
                    Reason::Stopped => Outcome::Stalled { detail },
                    // The run has the player: a pause, a skip, the volume or a stall (a key that reached the player,
                    // earbuds, buffering) spoilt the take, not the song. Once more from silence.
                    // Another song is loaded then: its link again.
                    Reason::TrackChanged if !retried => return self.wait(job, true, now),
                    _ if !retried => {
                        self.stage = Stage::Rewind { job, since: now, retried: true, seeked: false };
                        return vec![Action::Pause];
                    }
                    _ => Outcome::Stalled { detail },
                };
                self.finish(job, outcome, now, true)
            }
            Event::Completed { track, .. } => {
                if let Stage::Recording { job, retried, .. } = &self.stage
                    && matches(job, track).is_ok()
                {
                    self.stage = Stage::Writing { job: job.clone(), retried: *retried };
                    return vec![Action::Pause];
                }
                Vec::new()
            }
        }
    }

    /// A completed recording belongs to the current job.
    pub fn is_target(&self, track: &Track) -> bool {
        matches!(&self.stage, Stage::Writing { job, .. } if matches(job, track).is_ok())
    }

    /// `retry`: a damaged take may be played once more (not when the run stops after this song).
    pub fn written(&mut self, now: Instant, result: Written, retry: bool) {
        if let Stage::Writing { job, retried } = &self.stage {
            let job = job.clone();
            // Played again at once: the same dropouts twice prove them part of the master (they are only remembered
            // within one run, and Echolot queued Phantom of the Opera in four sessions, rejected each time).
            if retry && !*retried && let Written::Corrupt { detail } = &result {
                crate::log!("{}: {detail}, once more", job.label());
                self.stage = Stage::Rewind { job, since: now, retried: true, seeked: false };
                return;
            }
            self.finish(job, result.into(), now, false);
        }
    }
}

impl From<Written> for Outcome {
    fn from(result: Written) -> Outcome {
        match result {
            Written::Saved { file, note } => Outcome::Recorded { file, note },
            Written::Corrupt { detail } => Outcome::Stalled { detail },
            Written::Failed { error } => Outcome::Failed { detail: error },
        }
    }
}

/// Lower case letters and digits (umlauts kept), single spaces.
fn norm(s: &str) -> String {
    let s: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The title without "(feat. …)", "[…]", "(… Remix)" or " - Radio Edit".
fn base_title(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    let out = out.split(" - ").next().unwrap_or_default().to_owned();
    let lower = out.to_lowercase();
    let cut = [" feat. ", " feat ", " ft. ", " featuring "].iter().filter_map(|f| lower.find(f)).min();
    norm(cut.map_or(out.as_str(), |i| &out[..i]))
}

fn same_title(job: &Job, track: &Track) -> bool {
    norm(&job.title) == norm(&track.title) || !base_title(&job.title).is_empty() && base_title(&job.title) == base_title(&track.title)
}

/// The player shows the job's song: the title (additions tolerated), one of the artists, the length within 2 s.
pub fn matches(job: &Job, track: &Track) -> Result<(), String> {
    let (a, b) = (norm(&job.title), norm(&track.title));
    if !same_title(job, track) {
        return Err(format!("wrong song: \"{}\"", track.title));
    }
    if job.duration_ms > 0 && track.duration_ms.abs_diff(job.duration_ms) > LENGTH_TOLERANCE_MS {
        let clock = |ms: u64| format!("{}:{:02}", ms / 60_000, ms / 1000 % 60);
        return Err(format!("length {}, expected {}", clock(track.duration_ms), clock(job.duration_ms)));
    }
    // The app shows a renamed artist before the Web API does ("TheDoDo" -> "Pbb Yea"): the same title and length is
    // the song, a neighbour after an off-by-one differs in both.
    let renamed = a == b && job.duration_ms > 0;
    let shown = norm(&track.artist);
    let artist_ok = std::iter::once(&job.artist).chain(&job.artists).map(|n| norm(n)).any(|n| !n.is_empty() && (shown.contains(&n) || n.contains(&shown)));
    if !artist_ok && !shown.is_empty() && !renamed {
        return Err(format!("wrong artist: {}", track.artist));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job() -> Job {
        Job {
            id: Some(123),
            uri: "spotify:track:6fhlcLPTrpYfPXRT0pwnxk".into(),
            artist: "NYCO".into(),
            artists: vec!["NYCO".into()],
            title: "Feel It".into(),
            album: "Feel It".into(),
            duration_ms: 225_000,
            isrc: "DEUM72401234".into(),
        }
    }

    fn track(title: &str, artist: &str, ms: u64) -> Track {
        Track { title: title.into(), artist: artist.into(), album: String::new(), duration_ms: ms }
    }

    fn playing(t: &Track, pos: i64) -> Media {
        Media { playing: true, track: Some(t.clone()), position_ms: pos }
    }

    fn busy() -> Media {
        playing(&track("Mine", "Me", 100_000), 5_000)
    }

    #[test]
    fn a_song_already_loaded_is_started_from_zero_not_resumed_by_its_link() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        let loaded = Media { playing: false, track: Some(track("Feel It", "NYCO", 225_000)), position_ms: 0 };
        assert_eq!(r.assign(job(), t, &loaded), vec![Action::Restart]);
        // Play only once the player shows the start (or after a moment), never together with the seek.
        let still = Media { position_ms: 95_000, ..loaded.clone() };
        assert!(r.tick(t + Duration::from_millis(300), &still).is_empty());
        assert_eq!(r.tick(t + Duration::from_millis(400), &loaded), vec![Action::Play]);
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &loaded);
        assert_eq!(r.tick(t + SEEK_WAIT, &still), vec![Action::Play]);
        let mut r = Runner::new(t - GAP);
        let other = Media { playing: false, track: Some(track("Other Song", "NYCO", 200_000)), position_ms: 0 };
        assert_eq!(r.assign(job(), t, &other), vec![Action::Open]);
    }

    #[test]
    fn matching_tolerates_case_feat_and_versions_but_not_length() {
        let j = job();
        assert!(matches(&j, &track("feel it", "NYCO, Someone", 225_900)).is_ok());
        assert!(matches(&j, &track("Feel It (feat. Someone)", "NYCO", 225_000)).is_ok());
        assert!(matches(&j, &track("Feel It - Radio Edit", "NYCO", 224_000)).is_ok());
        assert!(matches(&j, &track("Feel It", "NYCO", 180_000)).is_err(), "another version has another length");
        assert!(matches(&j, &track("Other Song", "NYCO", 225_000)).is_err());
        assert!(matches(&j, &track("Feel It", "Renamed Artist", 225_400)).is_ok(), "a renamed artist: same title and length");
        assert!(matches(&j, &track("Feel It - Radio Edit", "Somebody Else", 225_000)).is_err());
        assert!(matches(&Job { duration_ms: 0, ..job() }, &track("Feel It", "Somebody Else", 225_000)).is_err());
        let umlaut = Job { title: "Probier's mal mit Gemütlichkeit".into(), artist: "Edgar Ott".into(), ..job() };
        assert!(matches(&umlaut, &track("Probier’s mal mit Gemütlichkeit", "Edgar Ott", 225_000)).is_ok());
    }

    #[test]
    fn records_the_right_song_and_pauses_at_the_end() {
        let t0 = Instant::now();
        let mut r = Runner::new(t0);
        assert!(!r.ready(t0));
        let t = t0 + GAP;
        assert!(r.ready(t));
        assert_eq!(r.assign(job(), t, &Media::default()), vec![Action::Open]);
        let song = track("Feel It", "NYCO", 225_000);
        assert!(r.tick(t, &Media::default()).is_empty(), "nothing plays yet");
        assert!(r.tick(t + Duration::from_secs(1), &playing(&song, 200)).is_empty());
        r.event(t + Duration::from_secs(1), &Event::Started(song.clone()));
        assert!(r.recording());
        let end = Event::Completed { track: song.clone(), samples: vec![], off_grid: 0, off_span: None, end_proven: true };
        assert_eq!(r.event(t + Duration::from_secs(226), &end), vec![Action::Pause]);
        assert!(r.is_target(&song));
        r.written(t + Duration::from_secs(227), Written::Saved { file: "a.flac".into(), note: None }, true);
        let done = r.take_done();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].1, Outcome::Recorded { file: "a.flac".into(), note: None });
        assert!(!r.ready(t + Duration::from_secs(227)), "a gap of silence before the next song");
        assert!(r.ready(t + Duration::from_secs(229)));
    }

    #[test]
    fn a_damaged_take_is_played_once_more() {
        let t = Instant::now();
        let song = track("Feel It", "NYCO", 225_000);
        let end = Event::Completed { track: song.clone(), samples: vec![], off_grid: 0, off_span: None, end_proven: true };
        let damaged = || Written::Corrupt { detail: "damaged: dropout at 0:38.264 (2.8 ms of silence)".into() };
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.event(t, &Event::Started(song.clone()));
        r.event(t + Duration::from_secs(226), &end);
        r.written(t + Duration::from_secs(227), damaged(), true);
        assert!(r.take_done().is_empty());
        assert_eq!(r.tick(t + Duration::from_secs(229), &Media::default()), vec![Action::Restart]);
        assert_eq!(r.tick(t + Duration::from_millis(229_100), &Media::default()), vec![Action::Play]);
        r.event(t + Duration::from_secs(230), &Event::Started(song.clone()));
        r.event(t + Duration::from_secs(455), &end);
        r.written(t + Duration::from_secs(456), damaged(), true);
        assert!(matches!(r.take_done()[0].1, Outcome::Stalled { .. }), "only once");
        // The pause at the end didn't hold: the repeat plays. Paused again before the restart.
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.event(t, &Event::Started(song.clone()));
        r.event(t + Duration::from_secs(226), &end);
        r.written(t + Duration::from_secs(227), damaged(), true);
        assert_eq!(r.tick(t + Duration::from_secs(229), &playing(&song, 2_200)), vec![Action::Pause]);
        let paused = Media { playing: false, track: Some(song.clone()), position_ms: 2_300 };
        assert_eq!(r.tick(t + Duration::from_millis(229_500), &paused), vec![Action::Restart]);
        // Spotify played on into the next song meanwhile (Windows): its link, not that song from 0:00.
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.event(t, &Event::Started(song.clone()));
        r.event(t + Duration::from_secs(226), &end);
        r.written(t + Duration::from_secs(227), damaged(), true);
        let next = Media { playing: false, track: Some(track("Next Song", "NYCO", 200_000)), position_ms: 0 };
        assert_eq!(r.tick(t + Duration::from_secs(229), &next), vec![Action::Open]);
        // Stopping after this song: no second take.
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.event(t, &Event::Started(song.clone()));
        r.event(t + Duration::from_secs(226), &end);
        r.written(t + Duration::from_secs(227), damaged(), false);
        assert!(matches!(r.take_done()[0].1, Outcome::Stalled { .. }));
    }

    #[test]
    fn corrects_an_album_that_starts_one_track_off() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let before = track("Intro", "NYCO", 60_000);
        assert_eq!(r.tick(t + Duration::from_secs(1), &playing(&before, 100)), vec![Action::Next]);
        // Still showing the wrong song for a moment: no new action.
        assert!(r.tick(t + Duration::from_millis(1_500), &playing(&before, 600)).is_empty());
        let right = track("Feel It", "NYCO", 225_000);
        // Not recorded from the skip: paused and played again from 0:00.
        assert_eq!(r.event(t + Duration::from_secs(2), &Event::Started(right.clone())), vec![Action::Pause]);
        assert!(!r.recording());
        let paused = Media { playing: false, ..playing(&right, 300) };
        assert_eq!(r.tick(t + Duration::from_secs(2) + GAP, &paused), vec![Action::Restart]);
        assert_eq!(r.tick(t + Duration::from_secs(4), &Media { position_ms: 0, ..paused }), vec![Action::Play]);
        r.event(t + Duration::from_secs(4), &Event::Started(right.clone()));
        assert!(r.recording());
        // Shown before its sound: the same.
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.tick(t + Duration::from_secs(1), &playing(&before, 100));
        assert_eq!(r.tick(t + Duration::from_secs(2), &playing(&right, 50)), vec![Action::Pause]);
        assert_eq!(r.stage(), "Rewind");
    }

    #[test]
    fn the_title_with_the_previous_songs_length_is_waited_for() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        assert!(r.tick(t + Duration::from_secs(1), &playing(&track("Feel It", "NYCO", 150_458), 100)).is_empty());
        assert!(r.tick(t + Duration::from_secs(3), &playing(&track("Feel It", "NYCO", 225_000), 2_100)).is_empty());
        assert_eq!(r.stage(), "Playing");
    }

    #[test]
    fn gives_up_after_next_and_two_previous() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let songs = ["A", "B", "C", "D"].map(|s| track(s, "X", 100_000));
        assert_eq!(r.tick(t, &playing(&songs[0], 0)), vec![Action::Next]);
        assert_eq!(r.tick(t, &playing(&songs[1], 0)), vec![Action::Previous]);
        assert_eq!(r.tick(t, &playing(&songs[2], 0)), vec![Action::Previous]);
        assert_eq!(r.tick(t, &playing(&songs[3], 0)), vec![Action::Pause]);
        assert!(matches!(r.take_done()[0].1, Outcome::WrongSong { .. }));
    }

    #[test]
    fn a_spoilt_take_is_played_again_once_and_the_player_stays_the_runs() {
        let t = Instant::now();
        let song = track("Feel It", "NYCO", 225_000);
        // Paused (earbuds, a key), skipped, a stall: no take-over during a run, the song from its start once more.
        for reason in [Reason::Paused, Reason::Seeked, Reason::Underrun, Reason::TrackChanged] {
            let mut r = Runner::new(t - GAP);
            r.assign(job(), t, &Media::default());
            r.event(t, &Event::Started(song.clone()));
            assert_eq!(r.event(t + Duration::from_secs(30), &Event::Dropped { track: song.clone(), reason }), vec![Action::Pause], "{reason:?}");
            assert!(r.take_done().is_empty());
            let again = if reason == Reason::TrackChanged {
                // Another song is loaded: its link again.
                let other = Media { playing: false, track: Some(track("Next", "NYCO", 200_000)), position_ms: 0 };
                r.tick(t + Duration::from_millis(30_200), &other)
            } else {
                r.tick(t + Duration::from_secs(32), &Media::default())
            };
            assert_eq!(again, vec![if reason == Reason::TrackChanged { Action::Open } else { Action::Restart }], "{reason:?}");
            r.tick(t + Duration::from_millis(32_100), &Media::default());
            r.event(t + Duration::from_secs(33), &Event::Started(song.clone()));
            assert_eq!(r.event(t + Duration::from_secs(60), &Event::Dropped { track: song.clone(), reason }), vec![Action::Pause], "{reason:?}");
            assert!(matches!(r.take_done()[0].1, Outcome::Stalled { .. }), "{reason:?}: twice is worth a later try");
        }
    }

    #[test]
    fn a_spoilt_start_is_tried_once_more() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let song = track("Feel It", "NYCO", 225_000);
        r.event(t, &Event::Started(song.clone()));
        // The new audio stream came up at the wrong volume: the engine fixed it and dropped the recording.
        assert_eq!(r.event(t + Duration::from_millis(400), &Event::Dropped { track: song.clone(), reason: Reason::VolumeChanged }), vec![Action::Pause]);
        assert!(r.take_done().is_empty());
        assert!(r.tick(t + Duration::from_millis(500), &Media::default()).is_empty());
        assert_eq!(r.tick(t + Duration::from_secs(2), &Media::default()), vec![Action::Restart]);
        assert_eq!(r.tick(t + Duration::from_millis(2_100), &Media::default()), vec![Action::Play]);
        // The second time it counts.
        r.event(t + Duration::from_secs(3), &Event::Started(song.clone()));
        r.event(t + Duration::from_secs(3), &Event::Dropped { track: song, reason: Reason::VolumeChanged });
        assert!(matches!(r.take_done()[0].1, Outcome::Stalled { .. }));
    }

    #[test]
    fn a_pause_right_after_the_start_starts_the_song_again() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let song = track("Feel It", "NYCO", 225_000);
        r.event(t, &Event::Started(song.clone()));
        assert_eq!(r.event(t + Duration::from_secs(1), &Event::Dropped { track: song, reason: Reason::Paused }), vec![Action::Pause]);
        assert!(r.take_done().is_empty());
        assert_eq!(r.tick(t + Duration::from_secs(3), &Media::default()), vec![Action::Restart]);
        assert_eq!(r.tick(t + Duration::from_millis(3_100), &Media::default()), vec![Action::Play]);
    }

    #[test]
    fn whatever_plays_is_paused_for_the_song() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        assert_eq!(r.assign(job(), t, &busy()), vec![Action::Pause]);
        let other = playing(&track("Mine", "Me", 100_000), 5_000);
        assert!(r.tick(t + Duration::from_secs(1), &other).is_empty(), "it still shows playing for a moment");
        assert_eq!(r.tick(t + Duration::from_secs(2), &Media::default()), vec![Action::Open]);
    }

    #[test]
    fn a_song_that_starts_beyond_the_beginning_is_put_back_to_the_start_once() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let song = track("Feel It", "NYCO", 225_000);
        // A stale position for a moment is no reason to act.
        assert!(r.tick(t + Duration::from_millis(300), &playing(&song, 95_000)).is_empty());
        assert!(r.tick(t + Duration::from_millis(1_000), &playing(&song, 95_700)).is_empty());
        // It stays beyond the start: the player resumed the song. Pause, then from the beginning after the gap.
        assert_eq!(r.tick(t + Duration::from_millis(2_000), &playing(&song, 96_700)), vec![Action::Pause]);
        let paused = Media { playing: false, track: Some(song.clone()), position_ms: 96_700 };
        assert!(r.tick(t + Duration::from_millis(2_500), &paused).is_empty());
        assert_eq!(r.tick(t + Duration::from_millis(3_300), &paused), vec![Action::Restart]);
        let at_start = Media { position_ms: 0, ..paused.clone() };
        assert_eq!(r.tick(t + Duration::from_millis(3_400), &at_start), vec![Action::Play]);
        assert!(r.tick(t + Duration::from_millis(3_600), &playing(&song, 200)).is_empty());
        r.event(t + Duration::from_millis(3_600), &Event::Started(song.clone()));
        assert!(r.recording());
        // Only once: a song that still won't start at the beginning fails.
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.tick(t, &playing(&song, 95_000));
        r.tick(t + Duration::from_secs(2), &playing(&song, 97_000));
        r.tick(t + Duration::from_secs(4), &paused);
        r.tick(t + Duration::from_secs(5), &playing(&song, 99_000));
        r.tick(t + Duration::from_secs(7), &playing(&song, 101_000));
        assert!(r.tick(t + Duration::from_secs(18), &playing(&song, 112_000)).contains(&Action::Pause));
        assert!(matches!(&r.take_done()[0].1, Outcome::Failed { detail } if detail.starts_with("started at ")));
    }

    #[test]
    fn a_late_start_without_a_clean_start_and_a_song_resumed_paused_start_again_from_zero() {
        let t = Instant::now();
        let song = track("Feel It", "NYCO", 225_000);
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.tick(t + Duration::from_secs(5), &playing(&song, 1_500));
        // The engine's wait for the clean start ends 5 s after the song showed.
        assert_eq!(r.event(t + Duration::from_secs(10), &Event::Dropped { track: song.clone(), reason: Reason::NoCleanStart }), vec![Action::Pause]);
        assert!(r.take_done().is_empty());
        let paused = Media { playing: false, track: Some(song.clone()), position_ms: 6_500 };
        assert_eq!(r.tick(t + Duration::from_secs(12), &paused), vec![Action::Restart]);

        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let resumed = Media { playing: false, track: Some(song.clone()), position_ms: 9_700 };
        assert!(r.tick(t + Duration::from_secs(1), &resumed).is_empty());
        assert_eq!(r.tick(t + Duration::from_millis(2_600), &resumed), vec![Action::Pause], "it may still start on its own");
        assert_eq!(r.tick(t + Duration::from_millis(3_900), &resumed), vec![Action::Restart]);
        assert_eq!(r.tick(t + Duration::from_millis(4_000), &Media { position_ms: 0, ..resumed }), vec![Action::Play]);
    }

    #[test]
    fn a_link_that_only_loads_the_song_is_played_from_zero() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let loaded = Media { playing: false, track: Some(track("Feel It", "NYCO", 225_000)), position_ms: 0 };
        assert!(r.tick(t + Duration::from_secs(1), &loaded).is_empty(), "it may still start on its own");
        assert_eq!(r.tick(t + Duration::from_millis(2_600), &loaded), vec![Action::Pause]);
        assert_eq!(r.tick(t + Duration::from_millis(3_900), &loaded), vec![Action::Restart]);
        assert_eq!(r.tick(t + Duration::from_secs(4), &loaded), vec![Action::Play]);
    }

    /// 23 Dec: "playing" at 0:00, silent, Pause ignored. The runner paused it every 1.2 s for hours.
    #[test]
    fn a_spotify_that_ignores_pause_ends_the_try() {
        let t = Instant::now();
        let song = track("Feel It", "NYCO", 225_000);
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        r.tick(t, &playing(&song, 0));
        r.event(t + Duration::from_secs(5), &Event::Dropped { track: song.clone(), reason: Reason::NoCleanStart });
        let pauses = (50..400).flat_map(|i| r.tick(t + Duration::from_millis(i * 100), &playing(&song, 0))).count();
        assert_eq!(pauses, 4, "at once, after 10 and 20 s, and giving up");
        assert_eq!(r.take_done()[0].1, Outcome::Stuck);
    }

    #[test]
    fn no_sound_on_this_pc() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let song = track("Feel It", "NYCO", 225_000);
        r.tick(t, &playing(&song, 0));
        assert!(r.tick(t + Duration::from_secs(3), &playing(&song, 3_000)).is_empty());
        assert_eq!(r.tick(t + Duration::from_secs(7), &playing(&song, 7_000)), vec![Action::Pause]);
        assert_eq!(r.take_done()[0].1, Outcome::NoSound);
    }

    #[test]
    fn a_player_that_never_starts_fails() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        assert!(r.tick(t + Duration::from_secs(20), &Media::default()).is_empty(), "the first start may take long");
        assert_eq!(r.tick(t + Duration::from_secs(26), &Media::default()), vec![Action::Pause]);
        assert!(matches!(r.take_done()[0].1, Outcome::Failed { .. }));
    }

    #[test]
    fn other_tracks_completing_are_not_the_target() {
        let t = Instant::now();
        let mut r = Runner::new(t - GAP);
        r.assign(job(), t, &Media::default());
        let other = track("Next One", "NYCO", 200_000);
        assert!(r.event(t, &Event::Completed { track: other.clone(), samples: vec![], off_grid: 0, off_span: None, end_proven: true }).is_empty());
        assert!(!r.is_target(&other));
    }
}
