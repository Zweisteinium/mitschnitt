# Spotify timing: what it reports against what it plays

Measured, not guessed. Look here before changing a limit in `passive.rs` or `runner.rs`, and add new measurements here.

**Rule: the audio decides, reports only hint.** Start = first sound after digital silence. End = digital silence at the
listed length. Spotify's status, position and title only say which song it is and when to look.

## New data: `timings.tsv`

Every attempt adds a line, on both platforms. The file is never rotated.

- Windows: `%LOCALAPPDATA%\Mitschnitt\timings.tsv`
- Linux: `~/.local/state/mitschnitt/timings.tsv`

| Column | Meaning |
|---|---|
| `start` | `play` (from 0:00), `link`, or `hand` (not started by Mitschnitt) |
| `sound_ms` | command to first sound |
| `lead_ms` | silence kept at the start of the recording |
| `shown_ms` | first sound to Spotify showing the song playing (negative: shown first) |
| `shown_at_ms` | the position it showed then |
| `drift_min_ms`, `drift_max_ms` | shown position minus recorded audio, over the song (negative: the report is late) |
| `next_ms` | how long before the listed end the next title showed |
| `end_ms` | listed length to the silence that ends the song, empty if none was found |
| `result` | `recorded`, `end not proven`, or why and when it was dropped |

## Start

| What | Windows | Linux |
|---|---|---|
| Play at 0:00 to first sound | 31 to 51 ms (24 starts) | not measured |
| Play leads to a recording | 150 of 152 | not measured |
| Link leads to a recording | 311 of 390 | not measured |
| Link to "playing" | median 1.2 s, 90 % under 3.8 s, up to 16.9 s | not measured |
| Link only loads the song, paused | 11 in a row on 27 Nov, others start on their own after 0.1 to 6 s | not measured |
| "Playing" after a Play shows | median 0.1 s, up to 4.4 s | not measured |
| Position reports | one every 4.5 s, about 15 ms old | asked for each time |
| New length before the new title | about 0.3 s | not seen |
| Length corrected while playing | 1.5 s in (by 1 to 370 ms) | not seen |
| While paused | the stream goes on with zeros | the stream stops |

- A link can resume a song where it was left (8 to 100 s in), and fades it in over 10 ms. Play from 0:00 is bit-exact.
- `spotify_cli play` damaged 2 of 2 takes about 12 s in. It is only used on the lock screen.

## During the song

| What | Windows | Linux |
|---|---|---|
| Position behind the audio | 3.0 to 4.8 s, all song long, in bursts (49 songs) | not seen |
| Position ahead of the audio | 3 to 5 s (18 songs, audio missing or the start missed) | not seen |
| Fade of a seek | 178 to 198 ms | 35 to 100 ms |
| Fade of a pause | 223 to 238 ms, starting about 60 ms after the command | not measured |

A real seek always fades. A jump in the position without a fade is a late report.

## End

| What | Windows | Linux |
|---|---|---|
| Pause before a repeat (repeat-one) | 500.0 ms of zeros (3 of 3) | at least 500 ms (18 of 18) |
| Pause without repeat-one | none within an album, 37.5 ms or 1.8 s otherwise | at least 500 ms (18 of 18) |
| Sound past the listed length | 0 ms in 225 of 226 ends, once 18 ms | up to 10.9 ms |
| Next title before the end | 1.17 to 1.8 s | 0.12 to 0.18 s, same album 1.22 to 1.52 s |
| Position back at 0:00 before the last samples | not measured | under 0.1 s |
| Crossfade | not measured | jumps to 0:00 9.4 s early |

- Runs switch repeat-one on for every song, so a pause always follows and proves the end, gapless albums included.
- A Pause sent into those 500 ms may not hold: the repeat then plays (16 Dec).

## Spotify hangs (Windows)

It says "playing", reports 0:00 again every 4.5 s, is silent, and ignores Pause (media keys and its own CLI alike).

| When | Lasted |
|---|---|
| 25 Nov (twice), 16 Dec (4 times) | 13 to 22 s, then it paused |
| 16 Nov, 23 Dec | did not recover (4 min and over 3.5 h), on 16 Nov gone with a new Spotify process |

So a run pauses again every 10 s, and after 30 s it restarts Spotify. Why it hangs is unknown.

## Spotify ignores every link (Windows)

On 26 Dec Spotify came to the front for each link but kept showing the song it had loaded, paused: 8 of 8 links in 6 min.
Play worked all along, and links still didn't after a whole song. Its CLI answered normally, its servers were reachable.
A new Spotify process took links again at once, on the same PC (up for 9 days) and version. Also seen on 20 Oct.

- Not a link sent too early: links 0.5 to 1.5 s before Spotify's media session was there worked (3 of 3).
- So a run restarts Spotify after 3 songs in a row that didn't start, once. If no song is recorded after that, it stops.

## Settled, don't try again

- Trusting the reported position for the start: it scattered by 86 ms and came up to 0.6 s late, later still in bursts.
- Reading a drop from the position alone: 49 good takes were thrown away as "skipped within the song".
- Repeating Pause without a limit: 3.5 h stuck on one song (23 Dec).
- Waiting for a song that shows as paused after its link: it needs a Play.
- Sending more links to a Spotify that ignores them: only a restart helped.
