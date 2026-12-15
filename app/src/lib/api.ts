import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export type Track = { title: string; artist: string; album: string; duration_ms: number };
/** `grid.bit24`: share of the audio arriving as exact 24-bit values (1 = untouched lossless source). `grid.volume`: an
 * exact 16-bit master arrives scaled by it (the player's volume below maximum). */
export type Status = { phase: "idle" | "waiting" | "recording"; track: Track | null; recorded_ms: number; level: [number, number]; rms: [number, number]; grid: { bit24: number; volume: number | null } | null };
export type Severity = "info" | "altered" | "corrupt";
export type Master = "bit16_exact" | "bit16_partly" | "bit24";
/** Lossy content: streamed lossy, or a lossless stream of a master made from a lossy file. */
export type Lossy = "stream" | "source";

export type Update =
  | { kind: "status"; status: Status }
  | { kind: "started"; track: Track; cover: string | null }
  | { kind: "player"; track: Track | null; playing: boolean; position_ms: number; cover: string | null }
  | { kind: "dropped"; track: Track; message: string }
  | { kind: "writing"; track: Track }
  | { kind: "exists"; track: Track; file: string }
  | { kind: "saved"; track: Track; file: string | null; size: number; format: Format; verdict: Severity; master: Master; exact: boolean; faded: boolean; lossy: Lossy | null; issues: string[]; echolot: boolean; frames: number; peak_dbfs: number | null }
  | { kind: "failed"; track: Track; error: string }
  | { kind: "key_blocked" }
  | { kind: "monitor_muted"; muted: boolean }
  | { kind: "monitor_volume"; volume: number }
  | { kind: "stopped"; error: string | null };

export type Source = { id: string; name: string; running: boolean; playing: boolean; title: string; artist: string };
export type SourceInfo = { app: string; device: string; rate: number };

export type Format = "flac" | "alac" | "opus" | "aac" | "mp3";
export type Settings = {
  out_dir: string;
  /** Songs that arrive bit-exact. */
  lossless_format: Format;
  /** Lossy streams and lossy masters: a lossy format encodes them a second time. */
  lossy_format: Format;
  template: string;
  keep_flagged: boolean;
  skip_existing: boolean;
  mark_files: boolean;
  protect_media_keys: boolean;
  keep_echolot_copies: boolean;
  echolot_url: string;
  /** Song texts from LRCLIB in the files' tags. */
  lyrics: boolean;
};

export type Platform = { os: string; monitor: boolean; media_keys: boolean; gain: number; alac: boolean; aac: boolean };

export type CheckState = "ok" | "warn" | "bad" | "check";
export type Check = { id: string; title: string; state: CheckState; detail: string; fix: string | null };

export type EcholotSession = {
  title: string;
  state: "running" | "paused" | "done" | "stopped";
  reason: string;
  total: number;
  done: number;
  filed: number;
  not_better: number;
  skipped: number;
  failed: number;
  minutes_left: number;
  /** `seconds_done` excludes the song being recorded. */
  seconds_total: number;
  seconds_done: number;
};
export type RecorderSnapshot = {
  /** "file": an exported list runs. */
  connection: "connected" | "offline" | "disconnected" | "file" | "";
  user: string;
  host: string;
  device: string;
  state: "idle" | "busy" | "recording" | "setup" | null;
  detail: string;
  session: EcholotSession | null;
  current: Track | null;
  uploads: number;
  error: string | null;
  done: number;
  total: number;
  paused: boolean;
  lagging: boolean;
};
export type RecorderUpdate = { kind: "snapshot"; snapshot: RecorderSnapshot } | { kind: "song"; job: Track; result: string; detail: string; moved: [string, string | null] | null };
type CardState = { snapshot: RecorderSnapshot; list: RecorderSnapshot | null; url: string; pairing: boolean };
/** `at`: Unix ms. `result`: Echolot's answer to the upload. */
export type HistoryRecord = { at: number; track: Track; file: string; size: number; format: Format | null; verdict: Severity; master: Master; exact: boolean; faded: boolean; lossy: Lossy | null; echolot: boolean; result: string | null; issues: string[]; frames: number | null; peak_dbfs: number | null; exists: boolean };

export const api = {
  sources: () => invoke<Source[]>("sources"),
  start: (app: string) => invoke<SourceInfo>("start", { app }),
  listening: () => invoke<SourceInfo | null>("listening"),
  stop: () => invoke<void>("stop"),
  stopAfterTrack: () => invoke<void>("stop_after_track"),
  recordFromStart: () => invoke<void>("record_from_start"),
  release: () => invoke<void>("release"),
  unmuteMonitor: () => invoke<void>("unmute_monitor"),
  setMonitorVolume: (volume: number) => invoke<void>("set_monitor_volume", { volume }),
  getSettings: () => invoke<Settings>("get_settings"),
  saveSettings: (settings: Settings) => invoke<void>("save_settings", { settings }),
  health: (app: string) => invoke<Check[]>("health", { app }),
  fix: (action: string, app: string) => invoke<string>("fix", { action, app }),
  open: (target: string) => invoke<void>("open", { target }),
  openLog: () => invoke<void>("open_log"),
  setTheme: (theme: "dark" | "light") => invoke<void>("set_theme", { theme }),
  /** Null when the picker was closed. */
  pickFolder: (start: string) => invoke<string | null>("pick_folder", { start }),
  /** With the default app for its type. */
  play: (file: string) => invoke<void>("play", { file }),
  platform: () => invoke<Platform>("platform"),
  history: () => invoke<HistoryRecord[]>("history"),
  /** What the player shows while not listening; `cover` reads its cover too (a data URL). */
  player: (app: string, cover: boolean) => invoke<{ track: Track | null; playing: boolean; position_ms: number; cover: string | null } | null>("player", { app, cover }),
  /** The cover a recording carries, as a data URL. */
  cover: (file: string) => invoke<string | null>("cover", { file }),
  /** Every tag in the file, under Vorbis names whatever the format. */
  tags: (file: string) => invoke<[string, string][]>("tags", { file }),
  echolotState: () => invoke<CardState>("echolot_state"),
  echolotConnect: (url: string) => invoke<void>("echolot_connect", { url }),
  echolotCode: (code: string) => invoke<void>("echolot_code", { code }),
  echolotCancel: () => invoke<void>("echolot_cancel"),
  echolotDisconnect: () => invoke<void>("echolot_disconnect"),
  echolotSession: (action: "pause" | "resume" | "stop") => invoke<void>("echolot_session", { action }),
  echolotSkip: () => invoke<void>("echolot_skip"),
  echolotList: (json: string) => invoke<void>("echolot_list", { json }),
  echolotListControl: (action: "skip" | "pause" | "resume" | "stop") => invoke<void>("echolot_list_control", { action }),
  onEcholotList: (handler: (u: RecorderUpdate) => void) => listen<RecorderUpdate>("echolot-list", (e) => handler(e.payload)),
  onEcholot: (handler: (u: RecorderUpdate) => void) => listen<RecorderUpdate>("echolot", (e) => handler(e.payload)),
  onEcholotConnect: (handler: (url: string) => void) => listen<string>("echolot-connect", (e) => handler(e.payload)),
  onEcholotError: (handler: (error: string) => void) => listen<string>("echolot-error", (e) => handler(e.payload)),
  onListening: (handler: (info: SourceInfo) => void) => listen<SourceInfo>("listening", (e) => handler(e.payload)),
  onUpdate: (handler: (u: Update) => void) => listen<Update>("update", (e) => handler(e.payload)),
};

/** File size as Explorer counts it (1 MB = 1024 KB). */
/** One decimal at most, none when it is 0: 24 MB, 22.8 MB, 44.1 kHz, 48 kHz. */
export function num(x: number): string {
  return String(Math.round(x * 10) / 10);
}

export function megabytes(bytes: number): string {
  return `${num(bytes / 1048576)} MB`;
}

/** Lengths and times in a finding, for its row (`fine` false: `1:30`, `10 ms`, `0.02 ms`) or its info card (`1:30.3`,
 * `10.4 ms`, `0.018 ms`). The texts come with times to the millisecond. */
export function readable(text: string, fine = false): string {
  return text
    .replace(/\b(\d+):(\d\d)\.(\d{3})\b/g, (_, m: string, s: string, ms: string) => {
      if (!fine) return `${m}:${s}`;
      const tenths = Math.round((+m * 60_000 + +s * 1000 + +ms) / 100);
      return `${Math.floor(tenths / 600)}:${String(Math.floor(tenths / 10) % 60).padStart(2, "0")}.${tenths % 10}`;
    })
    .replace(/\b([\d:.]+)-\1\b/g, "$1")
    .replace(/\b(\d+(?:\.\d+)?) (ms|s)\b/g, (_, x: string, unit: string) => {
      const v = +x;
      return `${v >= 1 ? (fine ? num(v) : Math.round(v)) : +v.toPrecision(fine ? 2 : 1)} ${unit}`;
    });
}

export function clock(ms: number): string {
  const s = Math.floor(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

