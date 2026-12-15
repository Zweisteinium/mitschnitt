<script lang="ts">
  import type { Snippet } from "svelte";

  let { label, actions, children }: { label: string; actions?: Snippet; children: Snippet } = $props();
</script>

<section class="panel">
  <header>
    <h2>{label}</h2>
    {#if actions}<div class="actions">{@render actions()}</div>{/if}
  </header>
  {@render children()}
</section>

<style>
  .panel {
    position: relative;
    padding: 16px 18px 18px;
    border: 1px solid var(--line);
    background: linear-gradient(180deg, color-mix(in srgb, var(--accent) 4.5%, transparent), color-mix(in srgb, var(--accent-2) 1.5%, transparent) 55%, transparent), var(--panel);
  }

  .panel::before {
    content: "";
    position: absolute;
    inset: -1px -1px auto -1px;
    height: 1px;
    background: var(--edge);
    opacity: 0.9;
  }

  .panel::after {
    content: "";
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 10px;
    height: 10px;
    border-right: 1px solid var(--accent-2);
    border-bottom: 1px solid var(--accent-2);
  }

  header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 14px;
    min-height: 26px;
  }

  h2 {
    display: flex;
    align-items: center;
    gap: 10px;
    margin: 0;
    font: 600 11px/1 var(--mono);
    letter-spacing: 0.16em;
    text-transform: uppercase;
    color: var(--muted);
  }

  /* The brand's mark, small: the accent the numbers gave. */
  h2::before {
    content: "";
    width: 6px;
    height: 6px;
    background: var(--accent);
    box-shadow: 0 0 8px var(--accent);
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 12px;
  }
</style>
