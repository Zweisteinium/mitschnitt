import { api, type Check, type Format, type Lossy, type Master, type Platform, type Settings, type Severity, type Source, type SourceInfo, type Status, type Track, type Update } from "./api";

type Outcome =
  | { outcome: "saved"; file: string | null; size: number; format: Format; verdict: Severity; master: Master; exact: boolean; faded: boolean; lossy: Lossy | null; issues: string[]; echolot: boolean; frames: number; peak_dbfs: number | null }
  | { outcome: "exists"; file: string }
  | { outcome: "dropped" | "failed"; message: string };

export type Entry = { id: number; at: Date; track: Track } & Outcome;

const ALTERED_IN_ROW = 2;

export type Tab = "record" | "library" | "setup" | "settings";

class Session {
  tab = $state<Tab>("record");
  sources = $state<Source[]>([]);
  selected = $state<string | null>(null);
  source = $state<SourceInfo | null>(null);
  status = $state<Status | null>(null);
  history = $state<Entry[]>([]);
  /** The player's cover per song of this run, by artist and title. */
  covers = $state<Record<string, string>>({});
  /** What the player shows, recorded or not (outside a session: polled). */
  player = $state<{ track: Track | null; playing: boolean; position_ms: number } | null>(null);
  /** Recorded to its end, being checked and saved. */
  writing = $state<Track | null>(null);
  settings = $state<Settings | null>(null);
  platform = $state<Platform | null>(null);
  checks = $state<Check[]>([]);
  checking = $state(false);
  fixing = $state<string | null>(null);
  notice = $state<string | null>(null);
  error = $state<string | null>(null);
  busy = $state(false);
  /** "Stop after track" was requested. */
  stopping = $state(false);
  /** When a media key was last swallowed (shown briefly). */
  keyBlockedAt = $state<number | null>(null);
  monitorMuted = $state(false);
  /** Null until the monitor reports it. */
  monitorVolume = $state<number | null>(null);
  /** Recordings in a row that didn't arrive bit-exact: a lossy stream, or a Spotify setting that changes the sound. */
  altered = $state(0);
  /** Files older than this are history, newer ones are in this run's list. */
  readonly startedAt = Date.now();
  #nextId = 0;
  #polling = false;
  #shown = "";
  /** Polls that still read the cover: right after a change the player may still show the previous one. */
  #coverReads = 0;
  /** Since when the player plays without a song. */
  #untitled = 0;

  get listening(): boolean {
    return this.source !== null;
  }

  /** Why Spotify's settings should be looked at, if they should. */
  get spotifyWarning(): string | null {
    const keys = this.checks.find((c) => c.id === "spotify_keys");
    if (keys) return keys.detail;
    if (this.altered >= ALTERED_IN_ROW) {
      return `Your last ${this.altered} recordings didn't arrive bit-exact. A Spotify setting may be changing the sound: its volume slider must be at maximum, and check Playback (crossfade, normalization, equalizer) and Audio quality (Lossless).`;
    }
    return null;
  }

  /** A change of Spotify's settings that Mitschnitt follows, for a note. */
  get spotifyNote(): string | null {
    return this.checks.find((c) => c.id === "spotify_moved")?.detail ?? null;
  }

  async dismissSpotifyWarning() {
    if (this.checks.some((c) => c.id === "spotify_keys")) await this.fix("spotify_keys");
    else this.altered = 0;
  }

  async dismissSpotifyNote() {
    await this.fix("spotify_keys");
  }

  get problems(): number {
    return this.checks.filter((c) => c.state === "bad").length;
  }

  async init() {
    await api.onUpdate((u) => this.#apply(u));
    // Echolot started listening for its songs.
    await api.onListening((info) => (this.source = info));
    this.source ??= await api.listening();
    this.platform = await api.platform();
    this.settings = await api.getSettings();
    await this.#try(async () => this.#setSources(await api.sources()));
    await this.check();
    setInterval(() => void this.#poll(), 1000);
  }

  async #poll() {
    if (this.#polling || this.listening || this.tab !== "record" || document.hidden) return;
    this.#polling = true;
    try {
      this.#setSources(await api.sources());
      const app = this.sources.find((s) => s.id === this.selected && s.running);
      const shown = app ? `${app.artist}
${app.title}` : "";
      if (shown !== this.#shown) [this.#shown, this.#coverReads] = [shown, 3];
      const player = app && (await api.player(app.id, this.#coverReads > 0));
      this.#coverReads = Math.max(0, this.#coverReads - 1);
      // Started meanwhile: the engine reports it now.
      if (!this.listening) {
        this.player = player ? { track: this.#held(player.track, player.playing), playing: player.playing, position_ms: player.position_ms } : null;
        if (player?.track && player.cover) this.covers[key(player.track)] = player.cover;
      }
    } catch {}
    this.#polling = false;
  }

  #setSources(sources: Source[]) {
    this.sources = sources;
    if (!sources.find((s) => s.id === this.selected)?.running) {
      this.selected = (sources.find((s) => s.running) ?? sources.find((s) => s.id === this.selected) ?? sources[0])?.id ?? null;
    }
  }

  async check() {
    this.checking = true;
    await this.#try(async () => {
      this.checks = await api.health(this.selected ?? "spotify");
    });
    this.checking = false;
  }

  async fix(action: string) {
    this.fixing = action;
    await this.#try(async () => {
      this.notice = await api.fix(action, this.selected ?? "spotify");
    });
    this.fixing = null;
    await this.check();
  }

  async start() {
    const app = this.selected;
    if (!app) return;
    this.busy = true;
    await this.#try(async () => {
      this.source = await api.start(app);
    });
    this.busy = false;
  }

  async stop() {
    this.busy = true;
    await this.#try(() => api.stop());
    this.busy = false;
  }

  setMonitorVolume(volume: number) {
    this.monitorVolume = volume;
    void this.#try(() => api.setMonitorVolume(volume));
  }

  async unmuteMonitor() {
    await this.#try(() => api.unmuteMonitor());
  }

  async recordFromStart() {
    await this.#try(() => api.recordFromStart());
  }

  async stopAfterTrack() {
    this.stopping = true;
    await this.#try(() => api.stopAfterTrack());
  }

  async save() {
    await this.#try(() => api.saveSettings($state.snapshot(this.settings!)));
  }

  async #try(action: () => Promise<void>) {
    this.error = null;
    try {
      await action();
    } catch (e) {
      this.error = String(e);
    }
  }

  #apply(u: Update) {
    switch (u.kind) {
      case "status":
        this.status = u.status;
        break;
      case "writing":
        this.writing = u.track;
        break;
      case "started":
        this.writing = null;
        if (u.cover) this.covers[key(u.track)] = u.cover;
        break;
      case "player":
        this.player = { track: this.#held(u.track, u.playing), playing: u.playing, position_ms: u.position_ms };
        // Read again 2 s after a change: right after it the player may still show the previous one.
        if (u.track && u.cover) this.covers[key(u.track)] = u.cover;
        break;
      case "saved":
        this.writing = null;
        if (u.lossy === "stream") this.altered++;
        else if (u.exact || u.faded) this.altered = 0;
        this.#log(u.track, { outcome: "saved", file: u.file, size: u.size, format: u.format, verdict: u.verdict, master: u.master, exact: u.exact, faded: u.faded, lossy: u.lossy, issues: u.issues, echolot: u.echolot, frames: u.frames, peak_dbfs: u.peak_dbfs });
        break;
      case "key_blocked": {
        const at = Date.now();
        this.keyBlockedAt = at;
        setTimeout(() => {
          if (this.keyBlockedAt === at) this.keyBlockedAt = null;
        }, 5000);
        break;
      }
      case "monitor_muted":
        this.monitorMuted = u.muted;
        break;
      case "monitor_volume":
        this.monitorVolume = u.volume;
        break;
      case "exists":
        this.writing = null;
        this.#log(u.track, { outcome: "exists", file: u.file });
        break;
      case "dropped":
        this.#log(u.track, { outcome: "dropped", message: u.message });
        break;
      case "failed":
        this.writing = null;
        this.#log(u.track, { outcome: "failed", message: u.error });
        break;
      case "stopped":
        this.source = null;
        this.status = null;
        this.player = null;
        this.writing = null;
        this.stopping = false;
        this.monitorMuted = false;
        this.monitorVolume = null;
        if (u.error) this.error = u.error;
        void api.release(); // the engine may have stopped by itself
        break;
    }
  }

  /** Spotify drops the song for about 1.5 s while it loads the next one (Windows, every start of a run): the card
   * keeps the last one meanwhile. An ad also plays without one, so not for long. */
  #held(track: Track | null, playing: boolean): Track | null {
    if (track || !playing) {
      this.#untitled = 0;
      return track;
    }
    this.#untitled ||= Date.now();
    return Date.now() - this.#untitled < 3000 ? (this.player?.track ?? null) : null;
  }

  coverOf(track: Track): string | null {
    return this.covers[key(track)] ?? null;
  }

  /** Echolot's answer moved a recording out of the waiting folder (`to`: null when it was deleted). */
  moved(from: string, to: string | null) {
    this.history = this.history.map((e) => (e.outcome === "saved" && e.file === from ? { ...e, file: to } : e));
  }

  #log(track: Track, outcome: Outcome) {
    this.history = [{ id: this.#nextId++, at: new Date(), track, ...outcome }, ...this.history].slice(0, 200);
  }
}

const key = (t: Track) => `${t.artist}
${t.title}`;

export const session = new Session();
