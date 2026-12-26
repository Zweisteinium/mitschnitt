//! Records every track from its first sample to its exact end, and drops anything not provably complete.
//!
//! A track starts at a silence-to-audio edge (Spotify leaves 10 ms of digital silence when a track is started). A
//! lossless source played at gain 0.5 arrives as exact 24-bit values; anything off that grid was altered on the way.
//!
//! What Spotify reports against what it plays, measured: docs/spotify-timing.md.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// `AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY`
pub const FLAG_GLITCH: u32 = 0x1;
/// `AUDCLNT_BUFFERFLAGS_SILENT`: the player delivered no audio.
pub const FLAG_SILENT: u32 = 0x2;
/// No packets arrived for a while (Linux): unlike silence the player rendered, sound may have been due.
pub const FLAG_GAP: u32 = 0x4;

const MIN_SILENCE_MS: u64 = 10;
/// Rendered zeros at the start of the capture prove nothing: the stream warms up with a few ms of zeros even mid-track.
const MIN_INITIAL_SILENCE_MS: u64 = 1_000;
/// A recording dropped this early by a title change was started under stale metadata: its start goes back to the pool.
const RELEASE_START_MS: u64 = 3_000;
/// A master's leading digital silence is kept when the player's stream starts right before it.
const MAX_LEAD_MS: u64 = 3_000;
/// After the runner's Play the sound came 31 to 51 ms later (24 starts of 8 songs without leading silence, Windows).
const PLAY_TO_SOUND_MS: u64 = 41;
/// Sound later than this after Play: the master begins with its own silence.
const LATE_SOUND_MS: u64 = 100;
/// From the link to Spotify showing the song playing: up to 16.9 s (Windows, 14 to 20 Oct). The song's start must
/// still be here then.
const LOOKBACK_MS: u64 = 20_000;
const WAIT_MS: u64 = 5_000;
const START_TOLERANCE_MS: i64 = 3_000;
const POSITION_MATCH_MS: i64 = 1_500;
const SEEK_TOLERANCE_MS: i64 = 3_000;
/// A new title may briefly come with the previous track's position.
const POSITION_SETTLE_MS: u64 = 2_000;
/// The player's status runs ahead of its audio: at the end it showed 0:00 again (repeat) while the last samples were
/// still on their way (under 0.1 s), and Spotify announces the next track about 0.3 s early (see the media watcher).
const END_MARGIN_MS: u64 = 500;
/// Where the reported length ends, the song's sound may still go on (up to 10.9 ms measured, Linux): the recording ends
/// where [`END_SILENCE_MS`] of digital silence begins, searched this far past the length. None there means the next
/// song or a skip followed: the end is unproven.
const END_SEARCH_MS: u64 = 50;
/// Spotify pauses at least 0.5 s between songs and before a repeat, always as rendered digital zeros (18 of 18,
/// Linux); a pause inside a song this long right at its listed end, with sound after it, would be cut. A gap in the
/// stream (a stall) is never taken for it: sound may follow.
// TODO(windows): measured on Linux only.
const END_SILENCE_MS: u64 = 200;
/// Spotify's pause before a repeat-one restart: 500.0 ms of zeros (Windows, 3 of 3), at least 0.5 s on Linux. Found
/// past the reported length by no more than the recording's leading silence, it proves the end of a start placed early
/// into silence ("Hey Dj" began 443 ms late after the Play, 16 Dec): that much silence goes, no sound.
const REPEAT_PAUSE_MS: u64 = 450;
/// The next title comes earlier still. Measured on Linux (Spotify 1.2.96): 0.12 to 0.18 s before the end when the next
/// song is from another album (digital silence follows), 1.22 to 1.52 s when it follows gaplessly on the same album.
/// A skip that late looks the same (neither the position nor the audio tells them apart), so a skip in the last 2 s
/// keeps the new song's first moments: accepted, as a gapless album would otherwise lose every song.
// Windows (SMTC): 1.17 to 1.8 s before the end into a gapless next track (3 measured).
const EARLY_ANNOUNCE_MS: u64 = 2_000;
/// Spotify's crossfade mixes a song's last seconds into what follows: with repeat-one it showed 0:00 9.4 s before the
/// listed end, and its mix (nearly every frame off the grid, for 9 s) reached us 1 s later. A seek to 0:00 left 35 ms
/// of fade (2 of 2, Linux, Spotify 1.3.4; 100 ms in earlier runs). A jump is judged on the audio that follows it.
const JUDGE_MS: u64 = 2_500;
const CROSSFADE_OFF_MS: u64 = 500;
/// A seek fades the audio out and in: 178 to 238 ms off the grid (5 of 5, Windows, 16 Dec), 35 ms on Linux.
const SEEK_FADE_MS: u64 = 20;
/// Spotify's position report ran 3.0 to 4.8 s behind its audio after a Play or a link, all song long, in bursts (49
/// drops from 25 Nov to 16 Dec, none with a fade; after a link the sound came before the shown 0:00). Its audio is
/// right: no fade and the player at most this far behind is a late report, not a seek.
const REPORT_LAG_MS: i64 = 6_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
}

impl Track {
    pub fn same_song(&self, other: &Track) -> bool {
        (&self.title, &self.artist, &self.album) == (&other.title, &other.artist, &other.album)
    }
}

#[derive(Debug, Clone, Default)]
pub struct Media {
    pub playing: bool,
    pub track: Option<Track>,
    /// Extrapolated to now while playing.
    pub position_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Paused,
    TrackChanged,
    Seeked,
    Underrun,
    Glitch,
    VolumeChanged,
    Stopped,
    MidTrack,
    NoCleanStart,
    Crossfade,
    /// Spotify's own slider below maximum: every sample scaled (`Grid::volume`).
    PlayerVolume,
}

impl Reason {
    pub fn message(self) -> &'static str {
        match self {
            Reason::Paused => "paused",
            Reason::TrackChanged => "another song started",
            Reason::Seeked => "skipped within the song",
            Reason::Underrun => "Spotify stalled",
            Reason::Glitch => "capture glitch",
            Reason::VolumeChanged => "volume changed",
            Reason::Stopped => "stopped",
            Reason::MidTrack => "started mid-song",
            Reason::NoCleanStart => "no clean start (gapless)",
            Reason::Crossfade => "Spotify's crossfade is on",
            Reason::PlayerVolume => "Spotify's volume is below maximum",
        }
    }
}

#[derive(Debug)]
pub enum Event {
    Started(Track),
    /// `samples` at the original level (24 bit); `off_grid`/`off_span`: frames that weren't exact, the first and last.
    /// `end_proven`: digital silence followed within [`END_SEARCH_MS`], so no sound is cut and nothing else follows.
    Completed { track: Track, samples: Vec<i32>, off_grid: usize, off_span: Option<(usize, usize)>, end_proven: bool },
    Dropped { track: Track, reason: Reason },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    Waiting,
    Recording,
}

/// Levels and grid since the last status.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub phase: Phase,
    pub track: Option<Track>,
    pub recorded_ms: u64,
    pub level: [f32; 2],
    pub rms: [f32; 2],
    /// `None` when only silence arrived.
    pub grid: Option<Grid>,
}

/// Share of non-zero frames on the 24-bit / 16-bit grid.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Grid {
    pub bit24: f32,
    pub bit16: f32,
    /// The audio is an exact 16-bit master scaled by this: a volume below maximum in the player.
    pub volume: Option<f32>,
}

/// Quiet values (in 16-bit steps) kept per status interval for [`volume_factor`].
const QUIET_MAX: f32 = 400.0;
const QUIET_KEPT: usize = 4_000;

#[derive(Default)]
struct GridCount {
    frames: u64,
    off24: u64,
    off16: u64,
    quiet: Vec<f32>,
}

impl GridCount {
    fn take(&mut self) -> Option<Grid> {
        let c = std::mem::take(self);
        let bit16 = 1.0 - c.off16 as f32 / c.frames.max(1) as f32;
        (c.frames > 0).then(|| Grid { bit24: 1.0 - c.off24 as f32 / c.frames as f32, bit16, volume: (bit16 < 0.99).then(|| volume_factor(&c.quiet)).flatten() })
    }
}

/// Spotify at 94 % volume (4 Nov) arrived as the 16-bit master × 0.9405 exactly: every value a whole multiple of the
/// factor. A lossy stream or a 24-bit master fits no factor. Its halves and thirds fit too, so the largest one counts.
fn volume_factor(quiet: &[f32]) -> Option<f32> {
    const FIT: f32 = 0.98;
    let fit = |values: &[f32], g: f32| values.iter().filter(|&&y| (y / g - (y / g).round()).abs() < 0.02).count() as f32 / values.len() as f32;
    // Coarse on the smallest values, where a factor 0.00025 off still lands within the tolerance.
    let small: Vec<f32> = quiet.iter().copied().filter(|y| y.abs() <= 40.0).collect();
    // Loud music had 81 of them in half a second; 50 random values never fit by chance (4 % each).
    if small.len() < 50 || quiet.len() < 500 {
        return None;
    }
    let coarse = (100..1999).rev().map(|i| i as f32 / 2000.0).find(|&g| fit(&small, g) >= FIT)?;
    let fine = (-50..=50).map(|i| coarse + i as f32 * 0.00001).max_by(|a, b| fit(quiet, *a).total_cmp(&fit(quiet, *b)))?;
    (fit(quiet, fine) >= FIT && fine < 0.999).then_some(fine)
}

enum State {
    Idle,
    /// `target`: where the clean start should lie (from the shown position).
    Waiting { track: Track, until: u64, target: i64 },
    /// `played`: when the runner sent Play.
    Armed { track: Track, played: u64 },
    /// `tail_off`: off-grid frames past `expected`, counted only if the end search keeps them. `gap`: the first frame
    /// past `expected` without packets; silence from there on proves no end. `tail_empty`: per frame past `expected`,
    /// whether the player rendered it as an empty buffer. `jump`: the frame, off-grid count and position minus recorded
    /// ms where the player jumped, while the audio after it is judged ([`JUDGE_MS`]). `lag`: how far its position runs
    /// behind (negative) since a jump without a fade. `shown`: the player showed the track playing. `lead`: frames of
    /// silence it starts with. `wait`: frames past `expected` recorded before the end is decided.
    Recording { track: Track, expected: usize, samples: Vec<i32>, off_grid: usize, off_span: Option<(usize, usize)>, tail_off: Vec<usize>, tail_empty: Vec<bool>, gap: Option<usize>, start: u64, jump: Option<(usize, usize, i64)>, lag: i64, synced: bool, shown: bool, lead: usize, wait: usize },
}

/// For `log::timing`: what the player was told and reported, on the wall clock (without packets, on Linux, frames stand
/// still).
#[derive(Default)]
struct Facts {
    /// "link" or "play", and when it was sent.
    asked: Option<(&'static str, Instant)>,
    sound: Option<Instant>,
    /// The player first showed the song playing: when, and at which position.
    shown: Option<(Track, Instant, i64)>,
    /// Least and most the shown position was ahead of the recorded audio.
    drift: Option<(i64, i64)>,
    /// How long before the listed end the next title showed.
    next_ms: Option<u64>,
}

pub struct Passive {
    facts: Facts,
    rate: u32,
    channels: usize,
    inv_gain: f64,
    state: State,
    /// Index of the next frame.
    frame: u64,
    /// The last `LOOKBACK_MS`: frames `[ring_first, frame)`, and per frame whether it was off the grid.
    ring: VecDeque<i32>,
    ring_off: VecDeque<bool>,
    ring_first: u64,
    zero_run: u64,
    zero_from: u64,
    /// The zero run contains "silent" packets: the stream wasn't rendering, so it is real silence.
    zero_silent: bool,
    silent_run: u64,
    /// Where the player's stream last started rendering.
    render_start: Option<u64>,
    /// Clean starts still inside the ring.
    starts: VecDeque<u64>,
    /// The player was told to start a song and its audio stayed silent up to the starts since.
    requested: bool,
    /// Finished or given up: not taken again until it changes or starts over.
    done: Option<Track>,
    last_position_ms: i64,
    /// A track first shown beyond the start, and since which frame.
    late: Option<(Track, u64)>,
    level: [f32; 2],
    energy: ([f64; 2], u64),
    grid: GridCount,
    scratch: Vec<i32>,
}

impl Passive {
    /// `gain`: the player's app volume, undone on every sample.
    pub fn new(rate: u32, channels: usize, gain: f32) -> Self {
        let ring_frames = ms_to_frames(LOOKBACK_MS, rate);
        Passive {
            facts: Facts::default(),
            rate,
            channels,
            inv_gain: 1.0 / gain as f64,
            state: State::Idle,
            frame: 0,
            ring: VecDeque::with_capacity(ring_frames * channels),
            ring_off: VecDeque::with_capacity(ring_frames),
            ring_first: 0,
            zero_run: 0,
            zero_from: 0,
            zero_silent: false,
            silent_run: 0,
            render_start: None,
            starts: VecDeque::new(),
            requested: false,
            done: None,
            last_position_ms: 0,
            late: None,
            level: [0.0; 2],
            energy: ([0.0; 2], 0),
            grid: GridCount::default(),
            scratch: vec![0; channels],
        }
    }

    /// One captured packet, interleaved.
    pub fn push(&mut self, data: &[f32], frames: usize, flags: u32) -> Vec<Event> {
        let mut events = Vec::new();
        let silent = flags & FLAG_SILENT != 0 || data.len() < frames * self.channels;
        if flags & FLAG_GLITCH != 0 {
            self.drop_recording(Reason::Glitch, &mut events);
        }
        if silent && !self.ending() {
            self.drop_recording(Reason::Underrun, &mut events);
        }
        if flags & FLAG_GAP != 0
            && let State::Recording { samples, gap, .. } = &mut self.state
        {
            gap.get_or_insert(samples.len() / self.channels);
        }

        let ch = self.channels;
        let min_silence = ms_to_frames(MIN_SILENCE_MS, self.rate) as u64;
        let ring_frames = ms_to_frames(LOOKBACK_MS, self.rate) as u64;
        let max_lead = ms_to_frames(MAX_LEAD_MS, self.rate) as u64;
        if silent {
            self.silent_run += frames as u64;
            self.render_start = None;
        } else {
            if self.silent_run >= min_silence {
                self.render_start = Some(self.frame);
            }
            self.silent_run = 0;
        }
        let (rate, judge, crossfade_off, seek_fade) = (self.rate, ms_to_frames(JUDGE_MS, self.rate), ms_to_frames(CROSSFADE_OFF_MS, self.rate), ms_to_frames(SEEK_FADE_MS, self.rate));
        for f in 0..frames {
            let (mut zero, mut off24, mut off16) = (true, false, false);
            for c in 0..ch {
                let (v, exact) = if silent { (0, true) } else { self.restore(data[f * ch + c]) };
                self.scratch[c] = v;
                zero &= v == 0;
                off24 |= !exact;
                off16 |= !exact || v % 256 != 0;
                if c < 2 {
                    let x = v as f32 / 8_388_608.0;
                    self.level[c] = self.level[c].max(x.abs());
                    self.energy.0[c] += (x * x) as f64;
                }
            }

            self.energy.1 += 1;
            if zero {
                if self.zero_run == 0 {
                    (self.zero_from, self.zero_silent) = (self.frame, false);
                }
                self.zero_silent |= silent;
                self.zero_run += 1;
            } else {
                self.grid.frames += 1;
                self.grid.off24 += off24 as u64;
                self.grid.off16 += off16 as u64;
                if off16 && self.grid.quiet.len() < QUIET_KEPT {
                    let quiet = self.scratch.iter().map(|v| *v as f32 / 256.0).filter(|y| *y != 0.0 && y.abs() <= QUIET_MAX);
                    self.grid.quiet.extend(quiet);
                }
                let initial = self.zero_from == 0 && !self.zero_silent && self.zero_run < ms_to_frames(MIN_INITIAL_SILENCE_MS, self.rate) as u64;
                if self.zero_run >= min_silence && !initial {
                    let mut start = self.render_start.take().filter(|r| self.frame - r <= max_lead).unwrap_or(self.frame);
                    // Windows renders zeros even while paused, so no stream start shows a master's own leading
                    // silence (2.26 s, Nature Sounds Artists): sound that comes late after the runner's Play is
                    // preceded by it. The player's own report of 0:00 scattered by 86 ms and lagged up to 0.6 s.
                    if cfg!(windows)
                        && !self.zero_silent
                        && let State::Armed { played, .. } = self.state
                        && self.zero_from <= played
                        && start.saturating_sub(played) > ms_to_frames(LATE_SOUND_MS, rate) as u64
                        && start - played <= max_lead
                    {
                        start = played + ms_to_frames(PLAY_TO_SOUND_MS, rate) as u64;
                    }
                    self.starts.push_back(start);
                    if let State::Waiting { track, .. } | State::Armed { track, .. } = &self.state {
                        // Only silence since the shown start: the master's own (Don't Worry, 3.9 s), and the
                        // position runs that far ahead all song, no seek. Sound before a late edge: a gap in the
                        // song taken for its start, which the seek check drops.
                        let synced = match self.state {
                            State::Waiting { target, .. } => {
                                self.frame as i64 - target <= ms_to_frames(SEEK_TOLERANCE_MS as u64, rate) as i64
                                    || self.zero_from as i64 > target + ms_to_frames(POSITION_MATCH_MS as u64, rate) as i64
                            }
                            _ => false,
                        };
                        let track = track.clone();
                        self.start_recording(track, start, synced, &mut events);
                    }
                } else {
                    // Seen once in 38 Plays: Spotify played on through the rewind.
                    if matches!(self.state, State::Armed { .. }) {
                        self.state = State::Idle;
                    }
                    self.requested &= !self.starts.is_empty();
                }
                self.zero_run = 0;
            }

            self.ring.extend(self.scratch.iter().copied());
            self.ring_off.push_back(off24);
            if self.frame + 1 - self.ring_first > ring_frames {
                self.ring.drain(..ch);
                self.ring_off.pop_front();
                self.ring_first += 1;
                while self.starts.front().is_some_and(|s| *s < self.ring_first) {
                    self.starts.pop_front();
                    self.requested = false;
                }
            }

            if let State::Recording { expected, samples, off_grid, off_span, tail_off, tail_empty, jump, lag, wait, .. } = &mut self.state {
                samples.extend_from_slice(&self.scratch);
                let i = samples.len() / ch - 1;
                if i >= *expected {
                    tail_empty.push(silent);
                }
                if off24 && i < *expected {
                    *off_grid += 1;
                    *off_span = Some(off_span.map_or((i, i), |(a, _)| (a, i)));
                } else if off24 {
                    tail_off.push(i);
                }
                if let Some((at, off, behind)) = *jump
                    && i + 1 >= at + judge
                {
                    let after = *off_grid + tail_off.len() - off;
                    crate::log!("after the jump: {} ms off the grid", frames_to_ms(after, rate));
                    if after < seek_fade && (-REPORT_LAG_MS..0).contains(&behind) {
                        crate::log!("no fade, so no seek: the player's position runs {} ms late", -behind);
                        (*lag, *jump) = (behind, None);
                    } else {
                        self.drop_recording(if after >= crossfade_off { Reason::Crossfade } else { Reason::Seeked }, &mut events);
                    }
                } else if jump.is_none() && samples.len() >= (*expected + *wait) * ch {
                    self.complete(&mut events);
                }
            }
            self.frame += 1;
        }

        if let State::Waiting { until, .. } = self.state && self.frame >= until {
            let State::Waiting { track, target, .. } = std::mem::replace(&mut self.state, State::Idle) else { unreachable!() };
            let off: Vec<String> = self.starts.iter().map(|s| format!("{:+}", (*s as i64 - target) * 1000 / self.rate as i64)).collect();
            let (mut peak, mut run, mut longest) = (0, 0, 0);
            for f in 0..self.ring.len() / self.channels {
                let p = (0..self.channels).map(|c| self.ring[f * self.channels + c].abs()).max().unwrap_or(0);
                peak = peak.max(p);
                run = if p == 0 { run + 1 } else { 0 };
                longest = longest.max(run);
            }
            // A Spotify that hangs shows the song from 0:00 again every 4.5 s, silent (1222 lines on 23 Dec).
            if peak == 0 && self.done.as_ref() == Some(&track) {
                return events;
            }
            crate::log!(
                "no clean start for \"{}\": silence ended {} ms from where the position puts its start; last {} ms: peak {:.1} dBFS, longest silence {} ms",
                track.title,
                if off.is_empty() { "nowhere".into() } else { off.join(", ") },
                frames_to_ms(self.ring.len() / self.channels, self.rate),
                20.0 * (peak as f64 / 8_388_608.0).log10(),
                frames_to_ms(longest, self.rate)
            );
            self.note(&track, 0, None, "NoCleanStart");
            self.done = Some(track.clone());
            events.push(Event::Dropped { track, reason: Reason::NoCleanStart });
        }
        events
    }

    pub fn media(&mut self, m: Media) -> Vec<Event> {
        let mut events = Vec::new();
        if let (true, Some(t)) = (m.playing, &m.track)
            && self.facts.shown.as_ref().is_none_or(|(s, ..)| !s.same_song(t))
            && !self.ending()
        {
            if let State::Recording { track, expected, samples, .. } = &self.state
                && !track.same_song(t)
            {
                self.facts.next_ms.get_or_insert(frames_to_ms(expected.saturating_sub(samples.len() / self.channels), self.rate));
            } else {
                self.facts.shown = Some((t.clone(), Instant::now(), m.position_ms));
            }
        }
        // Spotify corrected the length of the playing track 1.5 s in (239000 -> 239370 ms, measured).
        if let (State::Recording { track, expected, .. }, Some(shown)) = (&mut self.state, &m.track)
            && shown != track
            && shown.same_song(track)
        {
            crate::log!("length of \"{}\" changed from {} to {} ms", track.title, track.duration_ms, shown.duration_ms);
            *expected = ms_to_frames(shown.duration_ms, self.rate);
            *track = shown.clone();
            // Windows showed the new title with the previous song's length first (8 of 59 starts on 3 Nov): the
            // runner only takes the start with the right one, and waited for sound that was already being recorded.
            events.push(Event::Started(shown.clone()));
        }
        // After the runner's Play the player showed it playing over 1.5 s late in 14 of 38 Plays (up to 4.4 s,
        // Windows), until then paused or at the old position.
        if let State::Recording { track, expected, samples, synced, shown, .. } = &mut self.state {
            let elapsed_ms = frames_to_ms(samples.len() / self.channels, self.rate) as i64;
            let playing = m.playing && m.track.as_ref() == Some(track);
            // Past the end the repeat already shows 0:00.
            if playing && samples.len() < *expected * self.channels {
                let ahead = m.position_ms - elapsed_ms;
                self.facts.drift = Some(self.facts.drift.map_or((ahead, ahead), |(a, b)| (a.min(ahead), b.max(ahead))));
            }
            *shown |= playing;
            *synced |= playing && (m.position_ms - elapsed_ms).abs() <= SEEK_TOLERANCE_MS;
        }
        match &self.state {
            // A real pause at the end still ends it: the audio stops (silent packets, an underrun).
            State::Recording { track, expected, samples, off_grid, tail_off, jump, lag, synced, shown, .. } if frames_to_ms(expected.saturating_sub(samples.len() / self.channels), self.rate) > END_MARGIN_MS => {
                let recorded = samples.len() / self.channels;
                let (elapsed_ms, left_ms) = (frames_to_ms(recorded, self.rate) as i64, frames_to_ms(expected - recorded, self.rate));
                // No track at all: its metadata is being updated (seen 35 s before the end); a real change shows the
                // other track within a moment.
                // Unsynced, the position ran 3.9 s ahead all song and a pause in it was ignored (Don't Worry, 2 Nov).
                // Its own pause at the end (repeat-one) shows 0:00 or the end.
                let mid_song = m.track.as_ref() == Some(track) && m.position_ms > SEEK_TOLERANCE_MS && m.position_ms + (EARLY_ANNOUNCE_MS as i64) < track.duration_ms as i64;
                if !m.playing && (*synced || *shown && mid_song) {
                    crate::log!("paused with {left_ms} ms left");
                    self.drop_recording(Reason::Paused, &mut events);
                } else if let Some(shown) = m.track.as_ref().filter(|t| *t != track) {
                    if left_ms > EARLY_ANNOUNCE_MS {
                        crate::log!("track changed with {left_ms} ms left: recording {track:?}, the player shows {shown:?} at {} ms", m.position_ms);
                        self.drop_recording(Reason::TrackChanged, &mut events);
                    }
                } else if *synced && m.track.is_some() && jump.is_none() && (m.position_ms - elapsed_ms - lag).abs() > SEEK_TOLERANCE_MS {
                    crate::log!("seeked with {left_ms} ms left: recorded {elapsed_ms} ms, the player is at {} ms", m.position_ms);
                    // Audio off the grid already (a lossy stream, the app volume moved) can't show a crossfade.
                    let judge = ms_to_frames(JUDGE_MS, self.rate);
                    let before = self.ring_off.iter().rev().take(judge).filter(|o| **o).count();
                    if before >= ms_to_frames(CROSSFADE_OFF_MS, self.rate) {
                        self.drop_recording(Reason::Seeked, &mut events);
                    } else {
                        let mark = (recorded, *off_grid + tail_off.len(), m.position_ms - elapsed_ms);
                        if let State::Recording { jump, .. } = &mut self.state {
                            *jump = Some(mark);
                        }
                    }
                }
            }
            State::Waiting { track, .. } => {
                if !m.playing || m.track.as_ref() != Some(track) {
                    self.state = State::Idle;
                }
            }
            State::Recording { .. } | State::Armed { .. } | State::Idle => {}
        }

        if let (State::Idle, true, Some(track)) = (&self.state, m.playing, &m.track) {
            // Started over: a finished or dropped track may be taken again (the margin absorbs position jitter).
            let restarted = m.position_ms <= START_TOLERANCE_MS && self.last_position_ms > m.position_ms + 250;
            if restarted || self.done.as_ref() != Some(track) {
                self.consider_start(track.clone(), m.position_ms, &mut events);
            }
        }
        if m.playing {
            self.last_position_ms = m.position_ms;
        }
        events
    }

    /// Something outside the stream spoilt the recording (volume, devices).
    pub fn interrupt(&mut self, reason: Reason) -> Vec<Event> {
        let mut events = Vec::new();
        self.drop_recording(reason, &mut events);
        events
    }

    /// The player is told to start a song: an earlier clean start can't be its. Measured: the repeat-one restart of the
    /// song before played for a moment before the pause took effect, and its start was taken for the next song's.
    pub fn forget_starts(&mut self) {
        self.starts.clear();
        self.requested = true;
        self.facts = Facts { asked: Some(("link", Instant::now())), ..Facts::default() };
    }

    /// The runner opens the song again: one just dropped from it may start over. Without this the retry after a
    /// late title change never recorded (the last position seen was the next song's, so no restart showed; 8 of 8).
    pub fn retake(&mut self, wanted: impl Fn(&Track) -> bool) {
        if self.done.as_ref().is_some_and(wanted) {
            self.done = None;
        }
    }

    pub fn arm(&mut self, track: Track) {
        if !self.recording() {
            self.state = State::Armed { track, played: self.frame };
            self.facts = Facts { asked: Some(("play", Instant::now())), ..Facts::default() };
        }
    }

    pub fn disarm(&mut self) {
        if matches!(self.state, State::Armed { .. }) {
            self.state = State::Idle;
        }
    }

    pub fn stop(&mut self) -> Vec<Event> {
        let events = self.interrupt(Reason::Stopped);
        self.state = State::Idle;
        events
    }

    pub fn recording(&self) -> bool {
        matches!(self.state, State::Recording { .. })
    }

    pub fn recorded_ms(&self) -> u64 {
        match &self.state {
            State::Recording { samples, .. } => frames_to_ms(samples.len() / self.channels, self.rate),
            _ => 0,
        }
    }

    /// Resets the level meter.
    pub fn status(&mut self) -> Status {
        let (phase, track) = match &self.state {
            State::Idle => (Phase::Idle, None),
            State::Waiting { track, .. } | State::Armed { track, .. } => (Phase::Waiting, Some(track.clone())),
            State::Recording { track, .. } => (Phase::Recording, Some(track.clone())),
        };
        let level = std::mem::take(&mut self.level);
        let (sums, frames) = std::mem::take(&mut self.energy);
        let rms = sums.map(|s| if frames > 0 { (s / frames as f64).sqrt() as f32 } else { 0.0 });
        Status { phase, track, recorded_ms: self.recorded_ms(), level, rms, grid: self.grid.take() }
    }

    fn consider_start(&mut self, track: Track, position_ms: i64, events: &mut Vec<Event>) {
        if track.duration_ms == 0 {
            return;
        }
        if position_ms > START_TOLERANCE_MS {
            let since = match &self.late {
                Some((t, frame)) if *t == track => *frame,
                _ => {
                    self.late = Some((track.clone(), self.frame));
                    self.frame
                }
            };
            if self.frame - since >= ms_to_frames(POSITION_SETTLE_MS, self.rate) as u64 {
                self.late = None;
                self.done = Some(track.clone());
                events.push(Event::Dropped { track, reason: Reason::MidTrack });
            }
            return;
        }
        // After the link Windows showed the song playing late, its position then behind the audio: 14 of 15 failed
        // starts (14 to 20 Oct) first showed 0.5 s or more, none of 36 starts that showed less failed. A position
        // ahead of the only start since is a song resumed where it was.
        if self.requested
            && self.starts.len() == 1
            && position_ms <= frames_to_ms((self.frame - self.starts[0]) as usize, self.rate) as i64 + POSITION_MATCH_MS
        {
            self.late = None;
            self.start_recording(track, self.starts[0], false, events);
            return;
        }
        self.late = None;
        // The audio may already be running: its clean start lies `position` ago.
        let target = self.frame as i64 - ms_to_frames(position_ms.max(0) as u64, self.rate) as i64;
        let tolerance = ms_to_frames(POSITION_MATCH_MS as u64, self.rate) as i64;
        match self.starts.iter().rev().find(|s| (**s as i64 - target).abs() <= tolerance) {
            Some(&start) => self.start_recording(track, start, true, events),
            None => self.state = State::Waiting { track, until: self.frame + ms_to_frames(WAIT_MS, self.rate) as u64, target },
        }
    }

    fn start_recording(&mut self, track: Track, start: u64, synced: bool, events: &mut Vec<Event>) {
        let expected = ms_to_frames(track.duration_ms, self.rate);
        let mut samples = Vec::with_capacity(expected * self.channels);
        let first = (start - self.ring_first) as usize;
        samples.extend(self.ring.range(first * self.channels..));
        let (off, tail_off): (Vec<usize>, Vec<usize>) = self.ring_off.range(first..).enumerate().filter(|(_, o)| **o).map(|(i, _)| i).partition(|i| *i < expected);
        let (off_grid, off_span) = (off.len(), off.first().zip(off.last()).map(|(a, b)| (*a, *b)));
        // A start belongs to exactly one track.
        self.starts.retain(|s| *s > start);
        self.requested = false;
        events.push(Event::Started(track.clone()));
        let wait = self.end_search();
        let complete = samples.len() >= (expected + wait) * self.channels;
        let tail_empty = vec![false; (samples.len() / self.channels).saturating_sub(expected)];
        let lead = samples.chunks_exact(self.channels).take_while(|f| f.iter().all(|v| *v == 0)).count();
        let sounding = frames_to_ms((self.frame - start) as usize - lead.min((self.frame - start) as usize), self.rate);
        self.facts.sound = Instant::now().checked_sub(Duration::from_millis(sounding));
        (self.facts.drift, self.facts.next_ms) = (None, None);
        // Started from what the player showed playing, or armed before it shows it.
        let shown = !matches!(self.state, State::Armed { .. });
        self.state = State::Recording { track, expected, samples, off_grid, off_span, tail_off, tail_empty, gap: None, start, jump: None, lag: 0, synced, shown, lead, wait };
        if complete {
            self.complete(events);
        }
    }

    /// Frames read past the reported length before the end is decided.
    fn end_search(&self) -> usize {
        ms_to_frames(END_SEARCH_MS + END_SILENCE_MS, self.rate)
    }

    /// Past the reported length, waiting for the end to show.
    pub fn ending(&self) -> bool {
        matches!(&self.state, State::Recording { expected, samples, .. } if samples.len() >= *expected * self.channels)
    }

    /// The player stopped after the song and its stream with it (Linux sends nothing then): the rest is silence.
    pub fn stream_stopped(&mut self) -> Vec<Event> {
        match &self.state {
            State::Recording { expected, samples, wait, .. } if self.ending() => {
                let missing = (expected + wait).saturating_sub(samples.len() / self.channels);
                self.push(&vec![0.0; missing * self.channels], missing, 0)
            }
            _ => Vec::new(),
        }
    }

    fn complete(&mut self, events: &mut Vec<Event>) {
        let (ch, min, played) = (self.channels, ms_to_frames(END_SILENCE_MS, self.rate), ms_to_frames(MIN_SILENCE_MS, self.rate));
        let (search, pause) = (ms_to_frames(END_SEARCH_MS, self.rate), ms_to_frames(REPEAT_PAUSE_MS, self.rate));
        let State::Recording { expected, samples, tail_empty, gap, lead, wait, .. } = &mut self.state else { return };
        let (expected, lead, before_gap) = (*expected, *lead, gap.unwrap_or(usize::MAX));
        // Spotify's pause may begin as an empty buffer (11.6 ms seen), but it ends in played zeros: a late buffer
        // followed by sound does not.
        let empty = |f: usize| tail_empty.get(f - expected).copied().unwrap_or(false);
        let silent_from = |f: usize, len: usize| {
            f + len <= before_gap
                && samples.get(f * ch..(f + len) * ch).is_some_and(|s| s.iter().all(|v| *v == 0))
                && (f + len - played..f + len).all(|i| !empty(i))
        };
        // (end, leading frames that weren't the song's)
        let mut end = (expected..=expected + search).find(|f| silent_from(*f, min)).map(|f| (f, 0));
        if end.is_none() && lead > 0 {
            if *wait < lead + search + pause {
                *wait = lead + search + pause;
                return;
            }
            end = (expected..=expected + lead + search).find(|f| silent_from(*f, pause)).map(|f| (f, (f - expected).min(lead)));
        }
        let State::Recording { track, mut samples, mut off_grid, mut off_span, tail_off, .. } = std::mem::replace(&mut self.state, State::Idle) else { unreachable!() };
        let (cut, shift) = end.unwrap_or((expected, 0));
        samples.truncate(cut * ch);
        samples.drain(..shift * ch);
        for i in tail_off.into_iter().filter(|i| *i < cut) {
            off_grid += 1;
            off_span = Some(off_span.map_or((i, i), |(a, _)| (a, i)));
        }
        // Silence is never off the grid.
        let off_span = off_span.map(|(a, b)| (a - shift, b - shift));
        let ms = |f: usize| frames_to_ms(f, self.rate);
        crate::log!("end of {:?}: {}", track.title, match end {
            Some((f, 0)) => format!("silence {} ms past the reported length", ms(f - expected)),
            Some((f, shift)) => format!("Spotify's pause {} ms past the reported length, after {} ms of silence that weren't the song's", ms(f - expected), ms(shift)),
            None => "no silence after the reported length".into(),
        });
        self.note(&track, lead, end.map(|(f, _)| ms(f - expected)), if end.is_some() { "recorded" } else { "end not proven" });
        self.done = Some(track.clone());
        events.push(Event::Completed { track, samples, off_grid, off_span, end_proven: end.is_some() });
    }

    fn drop_recording(&mut self, reason: Reason, events: &mut Vec<Event>) {
        if !self.recording() {
            return;
        }
        let State::Recording { track, samples, start, lead, .. } = std::mem::replace(&mut self.state, State::Idle) else { unreachable!() };
        self.note(&track, lead, None, &format!("{reason:?} at {} ms", frames_to_ms(samples.len() / self.channels, self.rate)));
        let early = frames_to_ms(samples.len() / self.channels, self.rate) < RELEASE_START_MS;
        if reason == Reason::TrackChanged && early && start >= self.ring_first {
            let at = self.starts.partition_point(|s| *s < start);
            self.starts.insert(at, start);
        }
        self.done = Some(track.clone());
        events.push(Event::Dropped { track, reason });
    }

    fn note(&mut self, track: &Track, lead: usize, end_ms: Option<u64>, result: &str) {
        let f = std::mem::take(&mut self.facts);
        // Signed: the player often shows a song only after its sound, sometimes before.
        let after = |t: Instant, from: Instant| t.checked_duration_since(from).map_or_else(|| -(from.duration_since(t).as_millis() as i64), |d| d.as_millis() as i64);
        let shown = f.shown.filter(|(t, ..)| t.same_song(track));
        let text = |v: Option<i64>| v.map(|v| v.to_string()).unwrap_or_default();
        let fields = [
            f.asked.map_or("hand", |(how, _)| how).to_owned(),
            text(f.asked.zip(f.sound).map(|((_, asked), sound)| after(sound, asked))),
            text(f.sound.map(|_| frames_to_ms(lead, self.rate) as i64)),
            text(shown.as_ref().zip(f.sound).map(|((_, at, _), sound)| after(*at, sound))),
            text(shown.map(|(_, _, position)| position)),
            text(f.drift.map(|(a, _)| a)),
            text(f.drift.map(|(_, b)| b)),
            text(f.next_ms.map(|v| v as i64)),
            text(end_ms.map(|v| v as i64)),
            track.duration_ms.to_string(),
            result.to_owned(),
            format!("{} - {}", track.artist, track.title),
        ];
        crate::log::timing(&fields.join("\t"));
    }

    /// Undoes the gain and rounds to 24 bit; `true` when the value already was exact.
    fn restore(&self, x: f32) -> (i32, bool) {
        let v = x as f64 * self.inv_gain * 8_388_608.0;
        let r = v.round();
        (r.clamp(-8_388_608.0, 8_388_607.0) as i32, r == v)
    }
}

fn ms_to_frames(ms: u64, rate: u32) -> usize {
    ((ms * rate as u64 + 500) / 1000) as usize
}

fn frames_to_ms(frames: usize, rate: u32) -> u64 {
    frames as u64 * 1000 / rate as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 8_000;
    const GAIN: f32 = 0.5;

    fn track(ms: u64) -> Track {
        Track { title: "Song".into(), artist: "Artist".into(), album: String::new(), duration_ms: ms }
    }

    /// A deterministic 24-bit master, never exactly zero, and what the player hands over at `GAIN`.
    fn master(frames: usize, seed: i32) -> (Vec<i32>, Vec<f32>) {
        let samples: Vec<i32> = (0..frames * 2).map(|i| ((i as i32 * 7919 + seed) % 4_000_000) + 1_000).collect();
        let raw = samples.iter().map(|s| (*s as f64 / 8_388_608.0 * GAIN as f64) as f32).collect();
        (samples, raw)
    }

    fn feed(p: &mut Passive, raw: &[f32], events: &mut Vec<Event>) {
        for chunk in raw.chunks(160) {
            events.extend(p.push(chunk, chunk.len() / 2, 0));
        }
    }

    fn silence(p: &mut Passive, ms: u64, events: &mut Vec<Event>) {
        let frames = ms_to_frames(ms, RATE);
        events.extend(p.push(&[], frames, FLAG_SILENT));
    }

    fn playing(t: &Track, position_ms: i64) -> Media {
        Media { playing: true, track: Some(t.clone()), position_ms }
    }

    #[test]
    fn records_exactly_from_the_first_sample_to_the_track_length() {
        let t = track(2_000);
        let (orig, raw) = master(ms_to_frames(2_500, RATE), 1); // the player keeps going past the end
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 500, &mut ev);
        feed(&mut p, &raw[..800], &mut ev); // audio starts before the metadata arrives ...
        ev.extend(p.media(playing(&t, 50))); // ... which reports ~50 ms in
        feed(&mut p, &raw[800..], &mut ev);
        let done = completed(&ev).0;
        assert_eq!(done.len(), ms_to_frames(2_000, RATE) * 2);
        assert_eq!(done[..], orig[..done.len()], "restored samples must equal the master exactly");
        assert!(ev.iter().any(|e| matches!(e, Event::Completed { off_grid: 0, .. })), "an untouched source is on the grid");
    }

    fn zeros(p: &mut Passive, ms: u64, events: &mut Vec<Event>) {
        let frames = ms_to_frames(ms, RATE);
        events.extend(p.push(&vec![0.0; frames * 2], frames, 0));
    }

    fn completed(ev: &[Event]) -> (&Vec<i32>, bool) {
        ev.iter().find_map(|e| match e { Event::Completed { samples, end_proven, .. } => Some((samples, *end_proven)), _ => None }).expect("completed")
    }

    /// Measured on Linux: a song's sound went on 10.9 ms past its listed length, then Spotify's pause began.
    #[test]
    fn sound_past_the_listed_length_is_kept_up_to_the_pause() {
        let t = track(1_000);
        let (orig, raw) = master(ms_to_frames(1_011, RATE), 12);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        zeros(&mut p, 500, &mut ev);
        let (samples, proven) = completed(&ev);
        assert!(proven);
        assert_eq!(samples[..], orig[..], "every sample of sound, nothing cut");
    }

    #[test]
    fn the_songs_own_silence_at_the_end_proves_it() {
        let t = track(1_000);
        let (orig, raw) = master(ms_to_frames(900, RATE), 13);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        zeros(&mut p, 600, &mut ev); // the master's last 100 ms are silent, then the pause
        let (samples, proven) = completed(&ev);
        assert!(proven);
        assert_eq!(samples.len(), ms_to_frames(1_000, RATE) * 2);
        assert_eq!(samples[..orig.len()], orig[..]);
    }

    /// "Hey Dj" (16 Dec): the take began 443 ms before the song's sound, so Spotify's pause before the repeat came 443 ms
    /// past the listed length. It proves the end, and only the silence goes; a shorter gap is no pause.
    #[test]
    fn a_start_early_by_silence_ends_at_spotifys_pause_before_the_repeat() {
        let t = track(1_000);
        let (orig, raw) = master(ms_to_frames(1_000, RATE), 21);
        let early = ms_to_frames(443, RATE);
        for (gap, proven) in [(500, true), (300, false)] {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 300, &mut ev);
            ev.extend(p.push(&vec![0.0; early * 2], early, 0));
            feed(&mut p, &raw, &mut ev);
            zeros(&mut p, gap, &mut ev);
            feed(&mut p, &raw, &mut ev);
            let (samples, end_proven) = completed(&ev);
            assert_eq!(end_proven, proven, "{gap} ms");
            if proven {
                assert_eq!(samples[..], orig[..]);
            }
        }
    }

    /// A pause inside the song right at its listed length, with sound after it, is not the end.
    #[test]
    fn a_short_pause_at_the_listed_end_does_not_prove_it() {
        let t = track(1_000);
        let (_, raw) = master(ms_to_frames(1_000, RATE), 14);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        zeros(&mut p, 50, &mut ev);
        feed(&mut p, &raw[..ms_to_frames(300, RATE) * 2], &mut ev);
        zeros(&mut p, 500, &mut ev);
        let (samples, proven) = completed(&ev);
        assert!(!proven);
        assert_eq!(samples.len(), ms_to_frames(1_000, RATE) * 2);
    }

    /// Measured: Spotify's pause is rendered zeros, a gap only comes with a stall, pause or seek.
    #[test]
    fn a_stall_after_the_listed_length_proves_no_end() {
        let t = track(1_000);
        let (_, raw) = master(ms_to_frames(1_000, RATE), 16);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        ev.extend(p.push(&[], ms_to_frames(300, RATE), FLAG_SILENT | FLAG_GAP));
        let (samples, proven) = completed(&ev);
        assert!(!proven);
        assert_eq!(samples.len(), ms_to_frames(1_000, RATE) * 2);
    }

    /// Seen at the end of two songs: the pause began as 512 frames of empty buffers, then played zeros.
    #[test]
    fn a_pause_that_begins_as_an_empty_buffer_proves_the_end() {
        let t = track(1_000);
        let (orig, raw) = master(ms_to_frames(1_000, RATE), 18);
        for (empty_ms, then_sound, proven) in [(12, false, true), (300, false, false), (12, true, false)] {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 100, &mut ev);
            feed(&mut p, &raw, &mut ev);
            silence(&mut p, empty_ms, &mut ev);
            if then_sound {
                feed(&mut p, &raw[..ms_to_frames(300, RATE) * 2], &mut ev);
            }
            zeros(&mut p, 500, &mut ev);
            let (samples, end) = completed(&ev);
            assert_eq!(end, proven, "{empty_ms} ms empty, then sound: {then_sound}");
            assert_eq!(samples[..], orig[..]);
        }
    }

    #[test]
    fn an_armed_song_starts_with_the_sound_and_ignores_the_players_late_report() {
        let new = Track { title: "Next".into(), ..track(6_000) };
        let (orig, song) = master(ms_to_frames(6_000, RATE), 19);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 1_000, &mut ev);
        p.arm(new.clone());
        ev.extend(p.media(Media { playing: false, track: Some(new.clone()), position_ms: 12_400 }));
        silence(&mut p, 100, &mut ev);
        let second = ms_to_frames(1_000, RATE) * 2;
        feed(&mut p, &song[..second], &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Started(t) if t.title == "Next")), "{ev:?}");
        // Seen: still paused at the old position, then playing from 0:00 4.4 s late.
        ev.extend(p.media(Media { playing: false, track: Some(new.clone()), position_ms: 600 }));
        feed(&mut p, &song[second..second * 4], &mut ev);
        ev.extend(p.media(playing(&new, 0)));
        feed(&mut p, &song[second * 4..], &mut ev);
        zeros(&mut p, 500, &mut ev);
        let done = ev.iter().find_map(|e| match e { Event::Completed { track, samples, .. } if track.title == "Next" => Some(samples), _ => None });
        assert_eq!(done.expect("completed")[..], orig[..], "{ev:?}");
    }

    /// Measured (Windows): after the link Spotify showed the song playing 1.7 s after its sound began, at 0.6 s.
    #[test]
    fn after_the_link_the_first_start_is_the_songs_though_the_position_lags() {
        let t = track(6_000);
        let (orig, song) = master(ms_to_frames(6_000, RATE), 23);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 1_000, &mut ev);
        p.forget_starts();
        silence(&mut p, 100, &mut ev);
        let lag = ms_to_frames(2_300, RATE) * 2;
        feed(&mut p, &song[..lag], &mut ev);
        ev.extend(p.media(playing(&t, 600)));
        feed(&mut p, &song[lag..], &mut ev);
        zeros(&mut p, 500, &mut ev);
        assert_eq!(completed(&ev).0[..], orig[..], "{ev:?}");
    }

    #[test]
    fn a_stream_that_stops_after_the_song_ends_it() {
        let t = track(1_000);
        let (orig, raw) = master(ms_to_frames(1_000, RATE), 15);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        assert!(p.ending() && !ev.iter().any(|e| matches!(e, Event::Completed { .. })));
        ev.extend(p.stream_stopped());
        let (samples, proven) = completed(&ev);
        assert!(proven);
        assert_eq!(samples[..], orig[..]);
    }

    #[test]
    fn processed_audio_is_off_the_grid() {
        let t = track(1_000);
        let (_, mut raw) = master(ms_to_frames(1_000, RATE), 8);
        for x in &mut raw[1_000..1_100] {
            *x *= 0.97; // e.g. a fade or normalization: no longer exact 24-bit values
        }
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        silence(&mut p, 300, &mut ev);
        let off = ev.iter().find_map(|e| match e { Event::Completed { off_grid, .. } => Some(*off_grid), _ => None }).expect("completed");
        assert!((40..=50).contains(&off), "{off} frames off the grid");
        let grid = p.status().grid.expect("audio arrived");
        assert!(grid.bit24 < 1.0 && grid.bit24 > 0.9, "{grid:?}");
    }

    #[test]
    fn metadata_before_audio_waits_for_the_clean_start() {
        let t = track(1_000);
        let (orig, raw) = master(ms_to_frames(1_000, RATE), 2);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        assert_eq!(p.status().phase, Phase::Waiting);
        silence(&mut p, 200, &mut ev);
        feed(&mut p, &raw, &mut ev);
        silence(&mut p, 300, &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Completed { samples, .. } if samples[..] == orig[..])));
    }

    #[test]
    fn leading_silence_of_the_master_is_kept_when_the_stream_starts() {
        let t = track(1_000);
        let lead = ms_to_frames(20, RATE); // the master begins with 20 ms of digital silence
        let (body, raw_body) = master(ms_to_frames(1_000, RATE) - lead, 7);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 300, &mut ev); // stream not running: "no data" packets
        ev.extend(p.push(&vec![0.0; lead * 2], lead, 0)); // stream starts: rendered zeros ...
        feed(&mut p, &raw_body, &mut ev); // ... then the music
        silence(&mut p, 600, &mut ev);
        let done = completed(&ev).0;
        assert!(done[..lead * 2].iter().all(|s| *s == 0), "leading silence kept");
        assert_eq!(done[lead * 2..], body[..], "then the master, exactly");
    }

    #[test]
    fn stale_title_hands_the_start_to_the_actual_track() {
        // The player reports the new length before the new title: the recording starts under the old name.
        let stale = Track { title: "Previous".into(), ..track(5_000) };
        let actual = track(5_000);
        let (orig, raw) = master(ms_to_frames(5_000, RATE), 9);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 2_000, &mut ev);
        ev.extend(p.media(playing(&stale, 0)));
        feed(&mut p, &raw[..800], &mut ev);
        ev.extend(p.media(playing(&actual, 50))); // the title catches up
        feed(&mut p, &raw[800..], &mut ev);
        silence(&mut p, 300, &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Dropped { track, reason: Reason::TrackChanged } if track.title == "Previous")));
        let done = ev.iter().find_map(|e| match e { Event::Completed { track, samples, .. } if track.title == "Song" => Some(samples), _ => None });
        assert_eq!(done.expect("actual track recorded")[..], orig[..]);
    }

    #[test]
    fn song_dropped_by_a_late_title_change_is_taken_again_when_reopened() {
        let t = track(8_000);
        let next = Track { title: "Next".into(), ..track(8_000) };
        let (orig, raw) = master(ms_to_frames(8_000, RATE), 11);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 2_000, &mut ev);
        ev.extend(p.media(playing(&t, 0)));
        feed(&mut p, &raw[..raw.len() / 2], &mut ev);
        ev.extend(p.media(playing(&next, 12)));
        assert!(ev.iter().any(|e| matches!(e, Event::Dropped { reason: Reason::TrackChanged, .. })));
        ev.extend(p.media(Media { playing: false, track: Some(next), position_ms: 100 }));
        p.forget_starts();
        p.retake(|shown| *shown == t);
        silence(&mut p, 1_000, &mut ev);
        ev.extend(p.media(playing(&t, 0)));
        feed(&mut p, &raw, &mut ev);
        silence(&mut p, 300, &mut ev);
        let done = ev.iter().find_map(|e| match e { Event::Completed { samples, .. } => Some(samples), _ => None });
        assert_eq!(done.expect("recorded on the retry")[..], orig[..]);
    }

    #[test]
    #[cfg(windows)]
    fn a_masters_leading_silence_is_kept_from_the_runners_play() {
        // Windows renders zeros while paused: only the time of Play tells where the master's 2 s of silence begin.
        let t = track(5_000);
        let (orig, raw) = master(ms_to_frames(3_000, RATE), 12);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        zeros(&mut p, 1_000, &mut ev);
        p.arm(t.clone());
        ev.extend(p.media(playing(&t, 600))); // the player's report lags
        zeros(&mut p, PLAY_TO_SOUND_MS + 2_000, &mut ev);
        feed(&mut p, &raw, &mut ev);
        zeros(&mut p, 500, &mut ev);
        let (samples, end_proven) = completed(&ev);
        let lead = ms_to_frames(2_000, RATE) * 2;
        assert!(end_proven && samples.len() == lead + orig.len(), "{} samples", samples.len());
        assert!(samples[..lead].iter().all(|s| *s == 0) && samples[lead..] == orig[..]);
    }

    #[test]
    fn short_silence_at_capture_start_is_not_a_track_start() {
        // Listening starts 2 s into a song: the stream warms up with a few ms of zeros, then the song goes on.
        let t = track(10_000);
        let (_, raw) = master(ms_to_frames(3_000, RATE), 10);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.push(&vec![0.0; 2 * ms_to_frames(30, RATE)], ms_to_frames(30, RATE), 0);
        feed(&mut p, &raw[..1_600], &mut ev);
        ev.extend(p.media(playing(&t, 2_000)));
        feed(&mut p, &raw[1_600..], &mut ev);
        assert!(!ev.iter().any(|e| matches!(e, Event::Started(_))), "{ev:?}");
    }

    #[test]
    fn a_fade_in_is_located() {
        let t = track(1_000);
        let (_, mut raw) = master(ms_to_frames(1_000, RATE), 11);
        for (i, x) in raw[..160].iter_mut().enumerate() {
            *x *= (i / 2) as f32 / 80.0 + 0.003; // 10 ms ramp at 8 kHz
        }
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 0));
        silence(&mut p, 100, &mut ev);
        feed(&mut p, &raw, &mut ev);
        silence(&mut p, 300, &mut ev);
        let span = ev.iter().find_map(|e| match e { Event::Completed { off_span, .. } => Some(*off_span), _ => None }).expect("completed");
        assert!(matches!(span, Some((0, last)) if last < 80), "{span:?}");
    }

    /// Replays a real `listen --trace` folder (raw capture + player timeline) through the state machine:
    /// `MITSCHNITT_TRACE=<dir> cargo test -p mitschnitt-core replay_trace -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn replay_trace() {
        let dir = std::path::PathBuf::from(std::env::var("MITSCHNITT_TRACE").expect("MITSCHNITT_TRACE"));
        let bytes = std::fs::read(dir.join("raw.f32")).unwrap();
        let raw: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        // media lines: frame, "media", playing, "artist - title", duration_ms, position_ms
        let mut media: Vec<(u64, Media)> = Vec::new();
        for line in std::fs::read_to_string(dir.join("events.tsv")).unwrap().lines() {
            let f: Vec<&str> = line.split('\t').collect();
            if f.get(1) == Some(&"media") {
                let duration_ms: u64 = f[4].parse().unwrap();
                let track = (f[3] != "-").then(|| Track { title: f[3].into(), artist: String::new(), album: String::new(), duration_ms });
                media.push((f[0].parse().unwrap(), Media { playing: f[2] == "true", track, position_ms: f[5].parse().unwrap() }));
            }
        }
        let rate = 44_100;
        let mut p = Passive::new(rate, 2, 0.5);
        let (mut frame, mut next) = (0u64, 0usize);
        for chunk in raw.chunks(441 * 2) {
            for e in p.push(chunk, chunk.len() / 2, 0) {
                report(frame, e);
            }
            frame += (chunk.len() / 2) as u64;
            while next + 1 < media.len() && media[next + 1].0 <= frame {
                next += 1;
            }
            if let Some((at, m)) = media.get(next).filter(|(at, _)| *at <= frame) {
                let mut m = m.clone();
                if m.playing {
                    m.position_ms += ((frame - at) * 1000 / rate as u64) as i64;
                }
                for e in p.media(m) {
                    report(frame, e);
                }
            }
        }
        fn report(frame: u64, e: Event) {
            match e {
                Event::Started(t) => println!("{frame:>9} started   {}", t.title),
                Event::Dropped { track, reason } => println!("{frame:>9} dropped   {} ({reason:?})", track.title),
                Event::Completed { track, off_grid, off_span, .. } => println!("{frame:>9} completed {} off_grid={off_grid} {off_span:?}", track.title),
            }
        }
    }

    #[test]
    fn pause_stall_and_seek_discard_the_track() {
        let t = track(10_000);
        let (_, raw) = master(ms_to_frames(1_000, RATE), 3);
        type Interrupt = fn(&mut Passive, &Track) -> Vec<Event>;
        let interruptions: [(Interrupt, Reason); 3] = [
            (|p, t| p.media(Media { playing: false, track: Some(t.clone()), position_ms: 1_000 }), Reason::Paused),
            (|p, _| p.push(&[], 80, FLAG_SILENT), Reason::Underrun),
            (|p, t| {
                let mut ev = p.media(playing(t, 7_000));
                feed(p, &master(ms_to_frames(JUDGE_MS, RATE), 4).1, &mut ev);
                ev
            }, Reason::Seeked),
        ];
        for (interrupt, reason) in interruptions {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 100, &mut ev);
            feed(&mut p, &raw, &mut ev);
            ev.extend(interrupt(&mut p, &t));
            assert!(ev.iter().any(|e| matches!(e, Event::Dropped { reason: r, .. } if *r == reason)), "{reason:?}: {ev:?}");
        }
    }

    #[test]
    fn spotify_below_full_volume_is_named_with_its_factor() {
        // A quiet 16-bit master (values of a few hundred steps), as Spotify hands it over at `GAIN` times `volume`.
        let at = |volume: f64, noise: bool| -> Option<f32> {
            let mut p = Passive::new(RATE, 2, GAIN);
            let raw: Vec<f32> = (0..RATE as i64 * 2)
                .map(|i| {
                    let m = ((i * 7919) % 601 - 300) as f64 + if noise { (i % 7) as f64 * 0.37 } else { 0.0 };
                    (m * 256.0 * volume / 8_388_608.0 * GAIN as f64) as f32
                })
                .collect();
            let mut ev = Vec::new();
            feed(&mut p, &raw, &mut ev);
            p.status().grid.and_then(|g| g.volume)
        };
        let found = at(0.9405, false).expect("measured on 4 Nov");
        assert!((found - 0.9405).abs() < 0.0002, "{found}");
        // 9 Nov: the slider moved to about 80 %, the uploads came out 4.3 dB quieter.
        let found = at(0.61, false).expect("a lower slider");
        assert!((found - 0.61).abs() < 0.0002, "{found}");
        assert_eq!(at(1.0, false), None, "exact needs no factor");
        assert_eq!(at(1.0, true), None, "a lossy stream fits none");
    }

    /// Don't Worry (2 Nov): its sound began 3.9 s after Spotify showed 0:00, which then ran 3.9 s ahead all song. That
    /// was taken for a seek (shown at 0:00 first) or never synced, so a pause 49 s in was recorded as 30 s of silence.
    #[test]
    fn a_position_ahead_by_the_masters_leading_silence_is_no_seek_and_a_pause_still_counts() {
        let t = track(30_000);
        let (_, raw) = master(ms_to_frames(4_000, RATE), 6);
        let paused = |ms| Media { playing: false, track: Some(t.clone()), position_ms: ms };
        for armed in [false, true] {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = Vec::new();
            zeros(&mut p, 1_000, &mut ev);
            if armed {
                p.arm(t.clone());
                ev.extend(p.media(paused(0)));
            } else {
                ev.extend(p.media(playing(&t, 0)));
            }
            zeros(&mut p, 3_900, &mut ev);
            feed(&mut p, &raw, &mut ev);
            ev.extend(p.media(playing(&t, 7_900)));
            feed(&mut p, &raw[..ms_to_frames(JUDGE_MS, RATE) * 2], &mut ev);
            assert!(p.recording(), "armed={armed}: {ev:?}");
            // Its own pause at the end shows 0:00 or the end: not the user's.
            ev.extend(p.media(paused(0)));
            assert!(p.recording(), "armed={armed}: {ev:?}");
            ev.extend(p.media(paused(10_400)));
            assert!(ev.iter().any(|e| matches!(e, Event::Dropped { reason: Reason::Paused, .. })), "armed={armed}: {ev:?}");
        }
        // Sound before the late edge: a gap in the song was taken for its start, still a seek.
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        zeros(&mut p, 1_000, &mut ev);
        feed(&mut p, &raw, &mut ev);
        ev.extend(p.media(playing(&t, 0)));
        feed(&mut p, &raw, &mut ev);
        zeros(&mut p, 20, &mut ev);
        feed(&mut p, &raw[..ms_to_frames(100, RATE) * 2], &mut ev);
        ev.extend(p.media(playing(&t, 4_100)));
        feed(&mut p, &raw[..ms_to_frames(JUDGE_MS, RATE) * 2], &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Dropped { reason: Reason::Seeked, .. })), "{ev:?}");
    }

    /// Measured (Linux, Spotify 1.3.4): with crossfade the jump to 0:00 came 9.4 s early and nearly every frame after it
    /// was off the grid; a seek to 0:00 left 35 ms of fade.
    #[test]
    fn a_jump_followed_by_a_mix_is_spotifys_crossfade() {
        let t = track(10_000);
        let (_, raw) = master(ms_to_frames(4_000, RATE), 3);
        let off = |ms: u64| master(ms_to_frames(ms, RATE), 5).1.iter().map(|x| x * 0.7).collect::<Vec<f32>>();
        let on = |ms: u64| master(ms_to_frames(ms, RATE), 5).1;
        let dropped = |ev: &[Event]| ev.iter().find_map(|e| match e { Event::Dropped { reason, .. } => Some(*reason), _ => None });
        let cases: [(Vec<f32>, Vec<f32>, Option<Reason>); 3] = [
            (raw.clone(), off(JUDGE_MS), Some(Reason::Crossfade)),
            (raw.clone(), [off(35), on(JUDGE_MS)].concat(), Some(Reason::Seeked)),
            // Off the grid before the jump: a lossy stream can't show a crossfade.
            (off(4_000), Vec::new(), Some(Reason::Seeked)),
        ];
        for (before, after, reason) in cases {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 100, &mut ev);
            feed(&mut p, &before, &mut ev);
            ev.extend(p.media(playing(&t, 0)));
            let decided_at_once = dropped(&ev).is_some();
            feed(&mut p, &after, &mut ev);
            assert_eq!(dropped(&ev), reason, "{ev:?}");
            assert_eq!(decided_at_once, after.is_empty(), "judged on the audio after the jump");
        }
    }

    /// 16 Dec: Spotify's position ran 3 to 5 s behind its audio after Plays, every such jump without a fade; a real
    /// seek left 187 ms off the grid.
    #[test]
    fn a_late_position_without_a_fade_is_no_seek() {
        let t = track(30_000);
        let (_, raw) = master(ms_to_frames(8_000, RATE), 3);
        let on = |ms: u64| master(ms_to_frames(ms, RATE), 5).1;
        let fade = || master(ms_to_frames(200, RATE), 5).1.iter().map(|x| x * 0.7).collect::<Vec<f32>>();
        for (shown, kept) in [(4_400, true), (1_000, false)] {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 100, &mut ev);
            feed(&mut p, &raw, &mut ev);
            ev.extend(p.media(playing(&t, shown)));
            feed(&mut p, &on(JUDGE_MS), &mut ev);
            assert_eq!(p.recording(), kept, "shown at {shown} ms: {ev:?}");
            if kept {
                // Just as late later on: no jump. A real seek still is one.
                ev.extend(p.media(playing(&t, shown + JUDGE_MS as i64)));
                feed(&mut p, &on(JUDGE_MS), &mut ev);
                assert!(p.recording(), "{ev:?}");
                ev.extend(p.media(playing(&t, 20_000)));
                feed(&mut p, &[fade(), on(JUDGE_MS)].concat(), &mut ev);
                assert!(ev.iter().any(|e| matches!(e, Event::Dropped { reason: Reason::Seeked, .. })), "{ev:?}");
            }
        }
    }

    /// Seen on Linux: the next title up to 1.52 s before the end. A change earlier than 2 s still ends the recording.
    #[test]
    fn the_next_title_shortly_before_the_end_keeps_the_recording() {
        let (t, next) = (track(3_000), Track { title: "Next".into(), ..track(4_000) });
        let (_, raw) = master(ms_to_frames(3_000, RATE), 6);
        let at = |ms| ms_to_frames(ms, RATE) * 2;
        for (shown_at, completed) in [(1_100, true), (900, false)] {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 100, &mut ev);
            feed(&mut p, &raw[..at(shown_at)], &mut ev);
            ev.extend(p.media(playing(&next, 0)));
            feed(&mut p, &raw[at(shown_at)..], &mut ev);
            silence(&mut p, 300, &mut ev);
            assert_eq!(ev.iter().any(|e| matches!(e, Event::Completed { .. })), completed, "{ev:?}");
        }
    }

    /// Both seen in a real run: the title missing for a moment mid-track, and the song repeating at its end. A real
    /// pause at the end still costs the recording.
    #[test]
    fn a_missing_title_or_a_restart_at_the_end_keeps_the_recording() {
        let t = track(3_000);
        let (_, raw) = master(ms_to_frames(3_000, RATE), 5);
        let at = |ms| ms_to_frames(ms, RATE) * 2;
        for paused in [false, true] {
            let mut p = Passive::new(RATE, 2, GAIN);
            let mut ev = p.media(playing(&t, 0));
            silence(&mut p, 100, &mut ev);
            feed(&mut p, &raw[..at(1_000)], &mut ev);
            ev.extend(p.media(Media { playing: true, track: None, position_ms: 1_000 }));
            feed(&mut p, &raw[at(1_000)..at(2_900)], &mut ev);
            ev.extend(p.media(Media { playing: !paused, track: Some(t.clone()), position_ms: 0 }));
            if paused {
                silence(&mut p, 50, &mut ev);
            }
            feed(&mut p, &raw[at(2_900)..], &mut ev);
            silence(&mut p, 300, &mut ev);
            let completed = ev.iter().any(|e| matches!(e, Event::Completed { .. }));
            assert_eq!(completed, !paused, "{ev:?}");
        }
    }

    #[test]
    fn gapless_transition_has_no_clean_start() {
        let a = track(1_000);
        let b = Track { title: "Next".into(), ..track(1_000) };
        let (_, raw) = master(ms_to_frames(8_000, RATE), 5); // continuous audio, never silent
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&a, 0));
        silence(&mut p, 100, &mut ev);
        let one_s = ms_to_frames(1_000, RATE) * 2;
        let ending = one_s + ms_to_frames(300, RATE) * 2;
        feed(&mut p, &raw[..one_s], &mut ev);
        ev.extend(p.media(playing(&b, 0)));
        feed(&mut p, &raw[one_s..ending], &mut ev); // a completes, without a pause to prove its end
        ev.extend(p.media(playing(&b, 300)));
        feed(&mut p, &raw[ending..], &mut ev); // b starts without silence
        assert!(ev.iter().any(|e| matches!(e, Event::Completed { track, end_proven: false, .. } if track.title == "Song")));
        assert!(ev.iter().any(|e| matches!(e, Event::Dropped { track, reason: Reason::NoCleanStart } if track.title == "Next")));
    }

    #[test]
    fn joining_mid_track_is_skipped() {
        let t = track(60_000);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = p.media(playing(&t, 30_000));
        assert!(ev.is_empty(), "a position beyond the start may be stale for a moment");
        silence(&mut p, 2_100, &mut ev);
        ev.extend(p.media(playing(&t, 32_100)));
        assert!(matches!(ev[..], [Event::Dropped { reason: Reason::MidTrack, .. }]));
        assert!(p.media(playing(&t, 32_200)).is_empty(), "the same track is not reported again");
    }

    #[test]
    fn a_stale_position_settles_and_the_track_is_recorded() {
        // The new title arrives with the previous track's position, then the real one: recorded from the clean start.
        let t = track(1_000);
        let (_, raw) = master(ms_to_frames(1_000, RATE), 9);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 1_200, &mut ev);
        ev.extend(p.media(playing(&t, 95_000)));
        feed(&mut p, &raw[..ms_to_frames(300, RATE) * 2], &mut ev);
        ev.extend(p.media(playing(&t, 300)));
        feed(&mut p, &raw[ms_to_frames(300, RATE) * 2..], &mut ev);
        silence(&mut p, 300, &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Completed { .. })), "{ev:?}");
    }

    #[test]
    fn a_dropped_track_is_taken_again_when_it_starts_over() {
        let t = track(1_000);
        let (_, raw) = master(ms_to_frames(1_000, RATE), 5);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 1_200, &mut ev);
        ev.extend(p.media(playing(&t, 0)));
        feed(&mut p, &raw[..ms_to_frames(400, RATE) * 2], &mut ev);
        ev.extend(p.media(playing(&t, 400)));
        ev.extend(p.media(Media { playing: false, track: Some(t.clone()), position_ms: 400 }));
        assert!(ev.iter().any(|e| matches!(e, Event::Dropped { reason: Reason::Paused, .. })));
        // Back to the start while paused, a moment of silence, then played again from 0:00.
        ev.extend(p.media(Media { playing: false, track: Some(t.clone()), position_ms: 0 }));
        silence(&mut p, 300, &mut ev);
        ev.extend(p.media(playing(&t, 0)));
        feed(&mut p, &raw, &mut ev);
        silence(&mut p, 300, &mut ev);
        assert!(ev.iter().any(|e| matches!(e, Event::Completed { .. })), "{ev:?}");
    }

    #[test]
    fn a_corrected_length_is_taken_over() {
        let (short, long) = (track(2_000), track(3_000));
        let (_, raw) = master(ms_to_frames(3_000, RATE), 5);
        let mut p = Passive::new(RATE, 2, GAIN);
        let mut ev = Vec::new();
        silence(&mut p, 1_200, &mut ev);
        ev.extend(p.media(playing(&short, 0)));
        feed(&mut p, &raw[..ms_to_frames(400, RATE) * 2], &mut ev);
        ev.extend(p.media(playing(&long, 400)));
        feed(&mut p, &raw[ms_to_frames(400, RATE) * 2..], &mut ev);
        silence(&mut p, 300, &mut ev);
        let done = ev.iter().find_map(|e| match e { Event::Completed { track, samples, .. } => Some((track, samples.len())), _ => None });
        assert_eq!(done, Some((&long, raw.len())), "{ev:?}");
        // Announced again: the runner waiting for the right length took the first start for another song's (3 Nov).
        assert!(ev.iter().any(|e| matches!(e, Event::Started(t) if *t == long)), "{ev:?}");
    }
}
