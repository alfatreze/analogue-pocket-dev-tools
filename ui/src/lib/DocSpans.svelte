<script lang="ts">
  import type { InlineSpan } from './helpDocParser';
  export let spans: InlineSpan[] = [];
</script>

{#each spans as sp}
  {#if sp.type === 'code'}
    <code>{sp.text}</code>
  {:else if sp.type === 'strong'}
    <strong><svelte:self spans={sp.children} /></strong>
  {:else if sp.type === 'em'}
    <em><svelte:self spans={sp.children} /></em>
  {:else if sp.type === 'link'}
    <a href={sp.href} target="_blank" rel="noreferrer">{sp.text}</a>
  {:else}
    {sp.text}
  {/if}
{/each}
