<script lang="ts">
  import { api, type Track } from "../lib/api";
  import { full, type Card, type Quality } from "../lib/quality";
  import Cover from "./Cover.svelte";

  /** `file`: actions for it; `gone`: it was there once. `note`: after the verdict, in grey. `tagged`: a button that
   * shows the file's tags. */
  let { track, q, at, whenText, card, cover = null, file = null, gone = false, note = null, facts = null, tagged = false }: { track: Track; q: Quality; at: Date; whenText: string; card: Card; cover?: string | null; file?: string | null; gone?: boolean; note?: string | null; facts?: string | null; tagged?: boolean } = $props();

  const names: Record<string, string> = {
    TITLE: "Title",
    ARTIST: "Artist",
    ARTISTS: "Artists",
    ALBUM: "Album",
    ALBUMARTIST: "Album artist",
    TRACKNUMBER: "Track",
    DISCNUMBER: "Disc",
    ISRC: "ISRC",
    SPOTIFY_TRACK_ID: "Spotify ID",
    ENCODER: "Encoder",
    COMMENT: "Comment",
    COVER: "Cover",
  };
  /** Read from the file each time they open: it may have been retagged meanwhile. */
  let tags = $state<[string, string][] | string | null>(null);
  async function toggleTags(file: string) {
    if (tags) return (tags = null);
    tags = await api.tags(file).catch((e) => String(e));
  }
</script>

<li class:tagged>
  <Cover src={cover} file={gone ? null : file} size={40} />
  <span class="tag mono {q.tone}" title={q.text}>{q.tag}</span>
  <div class="main">
    <div class="name">{track.artist} – {track.title}</div>
    <div class="detail">
      <span class={q.tone}>{q.text}</span>
      {#if note}<span class="muted">{note}</span>{/if}
      <span class="tail">
        {#if facts}<span class="facts mono">{facts}</span>{/if}
        <span class="info" tabindex="0" role="button" aria-label="Details">
          <svg viewBox="0 0 14 14" aria-hidden="true"><circle cx="7" cy="4.1" r="0.95" /><rect x="6.2" y="5.9" width="1.6" height="4.6" rx="0.8" /></svg>
          <span class="card" role="tooltip">
            {#if card.findings.length}
              <span class="findings">{#each card.findings as line}<span>{line}</span>{/each}</span>
            {/if}
            <span class="facts-list">
              {#each card.facts as [label, value]}<span class="label mono">{label}</span><span>{value}</span>{/each}
            </span>
          </span>
        </span>
      </span>
    </div>
  </div>
  <span class="when mono muted" title={full(at)}>{whenText}</span>
  {#if gone}
    <span class="gone mono muted" title="Moved or deleted: {file}">gone</span>
  {:else if file}
    <span class="actions">
      {#if tagged}
        <button class="icon" class:on={tags} onclick={() => toggleTags(file)} title="Tags in the file" aria-label="Tags in the file" aria-expanded={!!tags}>
          <svg viewBox="0 0 16 16"><path d="M2 2h5.5l6.5 6.5-5.5 5.5-6.5-6.5z" /><circle cx="5.25" cy="5.25" r="1" /></svg>
        </button>
      {/if}
      <button class="icon" onclick={() => api.open(file)} title="Show in folder: {file}" aria-label="Show in folder">
        <svg viewBox="0 0 16 16"><path d="M1.5 3.5h4.5l1.5 1.5h7v8h-13z" /></svg>
      </button>
      <button class="icon" onclick={() => api.play(file)} title="Play" aria-label="Play">
        <svg viewBox="0 0 16 16"><path d="M4.5 2.5v11l9-5.5z" /></svg>
      </button>
    </span>
  {:else}
    <span></span>
  {/if}
  {#if tags}
    <div class="tags">
      {#if typeof tags === "string"}
        <span class="muted">{tags}</span>
      {:else if tags.length}
        <span class="facts-list">
          {#each tags as [key, value]}<span class="label mono" title={key}>{names[key] ?? key}</span><span>{value}</span>{/each}
        </span>
      {:else}
        <span class="muted">No tags in this file.</span>
      {/if}
    </div>
  {/if}
</li>

<style>
  li {
    display: grid;
    grid-template-columns: 40px 46px minmax(0, 1fr) auto 44px;
    gap: 12px;
    align-items: center;
    padding: 9px 0;
  }

  li.tagged {
    grid-template-columns: 40px 46px minmax(0, 1fr) auto 68px;
  }

  .tags {
    grid-column: 3 / -1;
    padding: 8px 10px;
    border: 1px solid var(--faint);
    font-size: 12px;
    user-select: text;
  }

  li + :global(li) {
    border-top: 1px solid var(--faint);
  }

  .tag {
    padding: 1px 0;
    text-align: center;
    font-size: 10px;
    letter-spacing: 0.1em;
    text-transform: uppercase;
    border: 1px solid currentColor;
  }

  .name {
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .detail {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    column-gap: 10px;
    font-size: 12px;
  }

  /* Length, size and the info mark wrap as one. */
  .tail {
    display: inline-flex;
    align-items: center;
    gap: 10px;
  }

  .facts {
    font-size: 11px;
    color: var(--muted);
    white-space: nowrap;
  }

  .info {
    position: relative;
    display: inline-grid;
    place-items: center;
    width: 14px;
    height: 14px;
    border: 1px solid var(--muted);
    border-radius: 50%;
    color: var(--muted);
    cursor: help;
  }

  .info > svg {
    width: 12px;
    height: 12px;
    fill: currentColor;
  }

  .info:hover,
  .info:focus-visible {
    color: var(--text);
    border-color: var(--text);
    outline: none;
  }

  .card {
    display: none;
    position: absolute;
    z-index: 10;
    top: 18px;
    right: -8px;
    width: max-content;
    max-width: min(420px, 70vw);
    padding: 8px 10px;
    background: var(--panel);
    border: 1px solid var(--line-strong);
    box-shadow: 0 4px 16px rgb(0 0 0 / 0.25);
    color: var(--text);
    font: 12px/1.45 var(--font);
    font-style: normal;
    font-weight: 400;
    cursor: text;
    user-select: text;
  }

  .info:hover .card,
  .info:focus-within .card {
    display: grid;
    gap: 8px;
  }

  .findings {
    display: grid;
    gap: 2px;
    padding-bottom: 8px;
    border-bottom: 1px solid var(--faint);
  }

  .facts-list {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 2px 12px;
    overflow-wrap: anywhere;
  }

  .label {
    font-size: 10px;
    line-height: 17px;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--muted);
  }

  .when {
    font-size: 11px;
  }

  .gone {
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.1em;
    text-align: right;
  }

  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 4px;
  }

  .icon {
    display: grid;
    place-items: center;
    width: 20px;
    height: 20px;
    padding: 0;
    border: none;
    background: none;
    color: var(--accent);
    opacity: 0.75;
  }

  .icon:hover,
  .icon.on {
    opacity: 1;
  }

  .icon svg {
    width: 14px;
    height: 14px;
    fill: none;
    stroke: currentColor;
    stroke-width: 1.4;
    stroke-linejoin: round;
  }
</style>
