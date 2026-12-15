<script lang="ts">
  import { onMount } from "svelte";
  import Panel from "../components/Panel.svelte";
  import { api, type Format, type Settings } from "../lib/api";
  import { echolot } from "../lib/echolot.svelte";
  import { look, type Accent, type Backdrop } from "../lib/look.svelte";
  import { session } from "../lib/session.svelte";

  const s = $derived(session.settings);
  type Choice = { value: Format; label: string; note: string; needs?: "alac" | "aac" };
  const losslessFormats: Choice[] = [
    { value: "flac", label: "FLAC", note: "Lossless, 16 or 24 bit like the master. Plays everywhere except Apple Music." },
    { value: "alac", label: "ALAC", note: "Lossless .m4a for Apple Music and iPhone.", needs: "alac" },
  ];
  const lossyFormats: Choice[] = [
    { value: "flac", label: "FLAC", note: "Exactly as streamed, about 4× the size of Opus." },
    { value: "opus", label: "Opus", note: "256 kbit/s. Plays in VLC, foobar2000, browsers and on Android, not in Apple Music." },
    { value: "aac", label: "AAC", note: "192 kbit/s .m4a. Plays on Apple devices and most car stereos.", needs: "aac" },
    { value: "mp3", label: "MP3", note: "320 kbit/s. Plays on anything, but larger for the same sound." },
  ];
  const accents: { value: Accent; label: string }[] = [
    { value: "cyan", label: "Cyan" },
    { value: "blue", label: "Blue" },
    { value: "violet", label: "Violet" },
    { value: "magenta", label: "Magenta" },
  ];
  const backdrops: { value: Backdrop; label: string }[] = [
    { value: "hex", label: "Hexagons" },
    { value: "grid", label: "Grid" },
    { value: "waves", label: "Waves" },
    { value: "flow", label: "Drifting waves" },
    { value: "gradient", label: "Gradient" },
  ];
  const extOf: Record<Format, string> = { flac: "flac", alac: "m4a", opus: "opus", aac: "m4a", mp3: "mp3" };

  const sample = { artist: "Daft Punk", title: "Digital Love", album: "Discovery", album_artist: "Daft Punk", track: "03" };
  /** Saved when the field is left. */
  let draft = $state<string | null>(null);
  const preview = $derived.by(() => {
    if (!s) return "";
    const filled = (draft ?? s.template).split("/").map((part) => part.replaceAll("{artist}", sample.artist).replaceAll("{title}", sample.title).replaceAll("{album_artist}", sample.album_artist).replaceAll("{album}", sample.album).replaceAll("{track}", sample.track).trim());
    return `${filled.join(" / ")}.${extOf[s.lossless_format]}`;
  });

  // ffmpeg, for AAC on Linux, may have been installed since the start.
  onMount(async () => (session.platform = await api.platform()));

  function set<K extends keyof Settings>(key: K, value: Settings[K]) {
    session.settings![key] = value;
    session.save();
  }
</script>

{#snippet choose(settings: Settings, key: "lossless_format" | "lossy_format", name: string, choices: Choice[])}
  {@const missing = choices.filter((f) => f.needs !== undefined && session.platform?.[f.needs] === false)}
  <div class="field">
    <span class="name mono">{name}</span>
    <div class="seg">
      {#each choices as f}
        {@const off = f.needs !== undefined && session.platform?.[f.needs] === false}
        <button class:on={settings[key] === f.value} disabled={off} title={off ? "Needs ffmpeg, which isn't installed" : undefined} onclick={() => set(key, f.value)}>{f.label}</button>
      {/each}
    </div>
    <span class="note muted">{choices.find((f) => f.value === settings[key])?.note}{missing.length ? ` ${missing.map((f) => f.label).join(", ")} needs ffmpeg: install it to pick it.` : ""}</span>
  </div>
{/snippet}

{#if s}
  <div class="grid">
    <Panel label="Output">
      <label class="field">
        <span class="name mono">Folder</span>
        <div class="row">
          <input value={s.out_dir} onchange={(e) => set("out_dir", e.currentTarget.value)} spellcheck="false" />
          <button
            class="btn"
            onclick={async (e) => {
              e.preventDefault();
              const dir = await api.pickFolder(s.out_dir);
              if (dir) set("out_dir", dir);
            }}>Choose…</button>
          <button class="btn" onclick={() => api.open(s.out_dir)}>Open</button>
        </div>
      </label>

      {@render choose(s, "lossless_format", "Lossless songs", losslessFormats)}
      {@render choose(s, "lossy_format", "Lossy songs", lossyFormats)}
      {#if s.lossy_format !== "flac"}
        <p class="info">
          These songs arrive lossy already. {lossyFormats.find((f) => f.value === s.lossy_format)?.label} encodes them a second time, inaudibly but no longer exact. FLAC keeps them exact. Echolot always gets FLAC.
        </p>
      {/if}

      <label class="field">
        <span class="name mono">File name</span>
        <input
          value={s.template}
          oninput={(e) => (draft = e.currentTarget.value)}
          onchange={(e) => {
            set("template", e.currentTarget.value);
            draft = null;
          }}
          spellcheck="false"
        />
        <span class="note muted"><code>{"{artist}"}</code> <code>{"{title}"}</code> <code>{"{album}"}</code> <code>{"{album_artist}"}</code> <code>{"{track}"}</code> · <code>/</code> makes folders</span>
        <span class="note mono preview">→ {preview}</span>
      </label>

      <p class="muted rate">The sample rate stays as streamed. Opus is always 48 kHz.</p>
      <div class="log">
        <span class="muted">What happened while recording, for tracking down problems.</span>
        <button class="btn" onclick={() => api.openLog()}>Show log</button>
      </div>
    </Panel>

    <Panel label="Behaviour">
      {#if session.platform?.media_keys}
        <label class="toggle">
          <input type="checkbox" checked={s.protect_media_keys} onchange={(e) => set("protect_media_keys", e.currentTarget.checked)} />
          <span>
            <span class="title">Ignore media keys while recording</span>
            <span class="note muted">Media keys, headset buttons and earbud ear detection can't stop a recording. Spotify's own pause button still does.</span>
          </span>
        </label>
      {/if}
      <label class="toggle">
        <input type="checkbox" checked={s.skip_existing} onchange={(e) => set("skip_existing", e.currentTarget.checked)} />
        <span>
          <span class="title">Skip songs you already have</span>
          <span class="note muted">No new recording when the file exists, in any format.</span>
        </span>
      </label>
      <label class="toggle">
        <input type="checkbox" checked={s.mark_files} onchange={(e) => set("mark_files", e.currentTarget.checked)} />
        <span>
          <span class="title">Mark files as Mitschnitt recordings</span>
          <span class="note muted">Encoder "Mitschnitt" and a comment like "Recorded from Spotify on 2026-11-05: bit-exact, 16-bit".</span>
        </span>
      </label>
      <label class="toggle">
        <input type="checkbox" checked={s.lyrics} onchange={(e) => set("lyrics", e.currentTarget.checked)} />
        <span>
          <span class="title">Add lyrics</span>
          <span class="note muted">From LRCLIB (lrclib.net), time-synced where available. Sends the song's artist, title, album and length there.</span>
        </span>
      </label>
      <label class="toggle">
        <input type="checkbox" checked={s.keep_flagged} onchange={(e) => set("keep_flagged", e.currentTarget.checked)} />
        <span>
          <span class="title">Keep flagged files</span>
          <span class="note muted">Altered or corrupt recordings stay in the folder. They're listed either way.</span>
        </span>
      </label>
      {#if s.echolot_url}
        <label class="toggle">
          <input type="checkbox" checked={s.keep_echolot_copies} onchange={(e) => set("keep_echolot_copies", e.currentTarget.checked)} />
          <span>
            <span class="title">Keep Echolot copies</span>
            <span class="note muted">Also keep what Echolot took in the output folder. Rejected ones always stay in "Not taken".</span>
          </span>
        </label>
      {/if}
      <p class="muted rate">Changes apply the next time you start recording.</p>
    </Panel>

    <Panel label="Appearance">
      <div class="field">
        <span class="name mono">Theme</span>
        <div class="seg">
          <button class:on={look.theme === "dark"} onclick={() => look.set("theme", "dark")}>Dark</button>
          <button class:on={look.theme === "light"} onclick={() => look.set("theme", "light")}>Light</button>
        </div>
      </div>
      <div class="field">
        <span class="name mono">Accent</span>
        <div class="seg">
          {#each accents as a}
            <button class:on={look.accent === a.value} onclick={() => look.set("accent", a.value)}><span class="swatch {a.value}"></span>{a.label}</button>
          {/each}
        </div>
      </div>
      <label class="field">
        <span class="name mono">Background</span>
        <select value={look.backdrop} onchange={(e) => look.set("backdrop", e.currentTarget.value as Backdrop)}>
          {#each backdrops as b}
            <option value={b.value}>{b.label}</option>
          {/each}
        </select>
      </label>
    </Panel>

    <Panel label="Development">
      <div class="dev">
        <span>
          <span class="title">Record an exported list</span>
          <span class="note muted">Records the songs of an Echolot export without a connection, for testing. Progress shows under Record.</span>
        </span>
        <label class="btn" class:disabled={echolot.listing || echolot.busy}>
          Choose list…
          <input type="file" accept=".json,application/json" disabled={echolot.listing || echolot.busy} onchange={(e) => {
              const input = e.currentTarget;
              if (input.files?.[0]) echolot.recordList(input.files[0]);
              input.value = "";
            }} />
        </label>
      </div>
      {#if echolot.error}<p class="error">{echolot.error}</p>{/if}
    </Panel>
  </div>
  <p class="about muted">
    Mitschnitt is open source:
    <button class="link mono" onclick={() => api.open("https://github.com/Zweisteinium/mitschnitt")}>github.com/Zweisteinium/mitschnitt</button>
    – ideas, bugs and a star are welcome there.
  </p>
{/if}

<style>
  .about {
    margin: 18px 0 0;
    font-size: 12px;
    text-align: center;
  }

  .link {
    border: none;
    background: none;
    padding: 0;
    color: var(--accent);
    font: inherit;
    cursor: pointer;
  }

  .link:hover {
    text-decoration: underline;
  }

  .dev {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 12px;
    align-items: center;
  }

  .dev .title,
  .dev .note {
    display: block;
  }

  .dev .note {
    font-size: 12px;
  }

  .dev label {
    cursor: pointer;
    white-space: nowrap;
  }

  .dev input {
    display: none;
  }

  .dev .disabled {
    opacity: 0.5;
    pointer-events: none;
  }

  .error {
    margin: 10px 0 0;
    font-size: 12px;
    color: var(--bad);
  }

  .grid {
    display: grid;
    grid-template-columns: 1.4fr 1fr;
    gap: 16px;
    align-items: start;
  }

  .field {
    display: grid;
    gap: 6px;
    margin-bottom: 18px;
  }

  .name {
    font-size: 11px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .row {
    display: grid;
    grid-template-columns: 1fr auto auto;
    gap: 8px;
  }

  input:not([type]) {
    width: 100%;
    padding: 7px 10px;
    border: 1px solid var(--faint);
    background: var(--panel-2);
    outline: none;
    font-family: var(--mono);
    font-size: 12px;
    user-select: text;
  }

  input:not([type]):focus {
    border-color: var(--line-strong);
  }

  .seg {
    display: flex;
    border: 1px solid var(--line);
    width: max-content;
  }

  .seg button {
    padding: 6px 16px;
    border: none;
    background: transparent;
    font-family: var(--mono);
    font-size: 12px;
    letter-spacing: 0.06em;
    color: var(--muted);
  }

  .seg button + button {
    border-left: 1px solid var(--line);
  }

  .seg button.on {
    background: var(--edge);
    color: var(--on-accent);
    font-weight: 700;
  }

  .swatch {
    display: inline-block;
    width: 8px;
    height: 8px;
    margin-right: 7px;
    border-radius: 50%;
    vertical-align: 1px;
  }

  .on .swatch {
    box-shadow: 0 0 0 1.5px var(--on-accent);
  }

  .swatch.cyan {
    background: #22d3ee;
  }

  .swatch.blue {
    background: #60a5fa;
  }

  .swatch.violet {
    background: #a78bfa;
  }

  .swatch.magenta {
    background: #e879f9;
  }

  :global([data-theme="light"]) .swatch.cyan {
    background: #0891b2;
  }

  :global([data-theme="light"]) .swatch.blue {
    background: #2563eb;
  }

  :global([data-theme="light"]) .swatch.violet {
    background: #7c3aed;
  }

  :global([data-theme="light"]) .swatch.magenta {
    background: #c026d3;
  }

  select {
    width: max-content;
    padding: 6px 10px;
    border: 1px solid var(--line);
    background: var(--panel-2);
    font-family: var(--mono);
    font-size: 12px;
    outline: none;
  }

  select:focus {
    border-color: var(--line-strong);
  }

  .seg button:disabled {
    opacity: 0.4;
    cursor: default;
  }

  .note {
    font-size: 12px;
  }

  .info {
    margin: -4px 0 14px;
    padding: 8px 10px;
    font-size: 12px;
    line-height: 1.5;
    color: var(--accent);
    border: 1px solid var(--line);
    background: color-mix(in srgb, var(--accent) 6%, transparent);
  }

  code {
    font-family: var(--mono);
    color: var(--accent);
  }

  .preview {
    color: var(--text);
  }

  .rate {
    margin: 0;
    font-size: 12px;
  }

  .log {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    margin-top: 16px;
    padding-top: 14px;
    border-top: 1px solid var(--faint);
    font-size: 12px;
  }

  .toggle {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: 12px;
    margin-bottom: 16px;
    cursor: pointer;
  }

  .toggle input {
    appearance: none;
    width: 16px;
    height: 16px;
    margin-top: 2px;
    border: 1px solid var(--line-strong);
    background: transparent;
  }

  .toggle input:checked {
    background: var(--edge);
    box-shadow: 0 0 8px color-mix(in srgb, var(--accent) 50%, transparent);
  }

  .toggle > span {
    display: grid;
  }

  .title {
    font-weight: 600;
  }

  @media (max-width: 840px) {
    .grid {
      grid-template-columns: 1fr;
    }
  }
</style>
