<script lang="ts">
  import { getVersion } from "@tauri-apps/api/app";
  import { onMount } from "svelte";
  import icon from "../icon.svg";
  import Echolot from "./components/Echolot.svelte";
  import List from "./components/List.svelte";
  import Now from "./components/Now.svelte";
  import RunControls from "./components/RunControls.svelte";
  import Session from "./components/Session.svelte";
  import SourceBar from "./components/SourceBar.svelte";
  import { api } from "./lib/api";
  import { echolot } from "./lib/echolot.svelte";
  import { session, type Tab } from "./lib/session.svelte";
  import Library from "./views/Library.svelte";
  import Settings from "./views/Settings.svelte";
  import Setup from "./views/Setup.svelte";

  const tabs: { id: Tab; label: string }[] = [
    { id: "record", label: "Record" },
    { id: "library", label: "Library" },
    { id: "setup", label: "Setup" },
    { id: "settings", label: "Settings" },
  ];

  let version = $state("");

  onMount(() => {
    session.init();
    echolot.init();
    getVersion().then((v) => (version = v));
  });
</script>

<div class="shell">
  <header>
    <div class="brand">
      <img class="mark" src={icon} alt="" />
      <span class="mono">MITSCHNITT</span>
      {#if version}<span class="version mono">v{version}</span>{/if}
    </div>
    <nav>
      {#each tabs as t}
        <button class="mono" class:on={session.tab === t.id} onclick={() => (session.tab = t.id)}>
          {t.label}{#if t.id === "setup" && session.problems > 0}<span class="count">{session.problems}</span>{/if}
        </button>
      {/each}
    </nav>
    <div class="end">
      <div class="status mono" class:live={session.listening} class:rec={session.status?.phase === "recording"}>
        <span class="dot"></span>{session.status?.phase === "recording" ? "REC" : session.listening ? "READY" : "IDLE"}
      </div>
      <RunControls />
    </div>
  </header>

  {#if session.error}
    <div class="error mono" role="alert">
      <span>{session.error}</span>
      <button onclick={() => (session.error = null)} aria-label="Dismiss">×</button>
    </div>
  {/if}

  {#if session.spotifyWarning}
    <div class="warning" role="status">
      <span>
        {session.spotifyWarning} If recordings seem affected, please
        <button class="link" onclick={() => api.open("https://github.com/Zweisteinium/mitschnitt/issues/new")}>open an issue</button>.
      </span>
      <button class="btn" onclick={() => session.dismissSpotifyWarning()}>Got it</button>
    </div>
  {:else if session.spotifyNote}
    <div class="note mono" role="status">
      <span>{session.spotifyNote}</span>
      <button onclick={() => session.dismissSpotifyNote()} aria-label="Dismiss">×</button>
    </div>
  {/if}

  <main>
    {#if session.tab === "record"}
      <SourceBar />
      <Now />
      {@const side = echolot.list || echolot.connected}
      <div class="below" class:side>
        <Session />
        {#if side}
          <div class="col">
            {#if echolot.list}<List />{/if}
            {#if echolot.connected}<Echolot />{/if}
          </div>
        {/if}
      </div>
    {:else if session.tab === "library"}
      <Library />
    {:else if session.tab === "setup"}
      <Setup />
    {:else}
      <Settings />
    {/if}
  </main>
</div>

<style>
  .shell {
    max-width: 1440px;
    margin: 0 auto;
    padding: 18px clamp(16px, 3vw, 40px) 40px;
  }

  header {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    padding-bottom: 14px;
    margin-bottom: 20px;
    border-bottom: 1px solid var(--line);
  }

  .brand {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 13px;
    font-weight: 700;
    letter-spacing: 0.3em;
  }

  .mark {
    width: 20px;
    height: 20px;
    filter: drop-shadow(0 0 6px rgba(34, 211, 238, 0.45));
  }

  .version {
    font-size: 10px;
    font-weight: 400;
    letter-spacing: 0.08em;
    color: var(--muted);
    opacity: 0.7;
  }

  nav {
    display: flex;
    border: 1px solid var(--line);
  }

  nav button {
    position: relative;
    padding: 7px 18px;
    border: none;
    background: transparent;
    font-size: 11px;
    letter-spacing: 0.16em;
    text-transform: uppercase;
    color: var(--muted);
  }

  nav button + button {
    border-left: 1px solid var(--line);
  }

  nav button.on {
    color: var(--text);
    background: rgba(34, 211, 238, 0.08);
    box-shadow: inset 0 -2px 0 var(--cyan);
  }

  .count {
    margin-left: 8px;
    padding: 0 5px;
    background: var(--bad);
    color: #05070a;
    font-weight: 700;
  }

  .end {
    justify-self: end;
    display: flex;
    align-items: center;
    gap: 16px;
  }

  .status {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11px;
    letter-spacing: 0.16em;
    color: var(--muted);
  }

  .status .dot {
    width: 7px;
    height: 7px;
    background: var(--faint);
  }

  .status.live {
    color: var(--cyan);
  }

  .status.live .dot {
    background: var(--cyan);
    box-shadow: 0 0 10px var(--cyan);
  }

  .status.rec {
    color: var(--rec);
  }

  .status.rec .dot {
    background: var(--rec);
    box-shadow: 0 0 10px var(--rec);
  }

  .below {
    display: grid;
    gap: 16px;
    align-items: start;
    margin-top: 16px;
  }

  /* Echolot's three buttons need 376 px on one line (measured). */
  .below.side {
    grid-template-columns: minmax(0, 1fr) clamp(420px, 34%, 480px);
  }

  .col {
    display: grid;
    gap: 16px;
    min-width: 0;
  }

  .error {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 16px;
    padding: 9px 14px;
    font-size: 12px;
    border: 1px solid rgba(251, 113, 133, 0.5);
    background: rgba(251, 113, 133, 0.07);
    color: var(--bad);
  }

  .warning {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 16px;
    margin-bottom: 16px;
    padding: 10px 14px;
    font-size: 12px;
    line-height: 1.5;
    border: 1px solid rgba(251, 191, 36, 0.5);
    background: rgba(251, 191, 36, 0.07);
    color: var(--warn);
  }

  .warning .link {
    border: none;
    background: none;
    padding: 0;
    color: var(--cyan);
    font: inherit;
    text-decoration: underline;
    cursor: pointer;
  }

  .warning .btn {
    flex: none;
  }

  .note {
    display: flex;
    justify-content: space-between;
    gap: 12px;
    margin-bottom: 16px;
    padding: 6px 12px;
    font-size: 11px;
    border: 1px solid var(--line);
    color: var(--muted);
  }

  .error button,
  .note button {
    border: none;
    background: none;
    color: inherit;
    font-size: 16px;
    line-height: 1;
  }

  @media (max-width: 960px) {
    .below.side {
      grid-template-columns: 1fr;
    }
  }
</style>
