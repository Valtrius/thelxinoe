<script lang="ts">
  import { tick, type Snippet } from 'svelte';
  import { Pencil } from '@lucide/svelte';
  import { twMerge } from 'tailwind-merge';
  import Button from '../ui/Button.svelte';
  import { formControlClass } from '../ui/styles';

  let {
    name,
    busy,
    rename,
    children,
  }: {
    name: string;
    busy: boolean;
    /** Resolves to whether the new name was saved. */
    rename: (name: string) => Promise<boolean>;
    children: Snippet;
  } = $props();
  let editing = $state(false);
  let value = $state('');
  let pencil = $state<HTMLElement>();

  async function stop() {
    editing = false;
    await tick();
    pencil?.querySelector('button')?.focus();
  }
  async function save(event: SubmitEvent) {
    event.preventDefault();
    const next = value.trim();
    if (!next || next === name || (await rename(next))) await stop();
  }
</script>

{#if editing}
  <form class="flex min-w-0 items-center gap-2 compact:w-full" onsubmit={save}>
    <input
      class={twMerge(formControlClass, 'w-56 py-1.5 compact:w-full')}
      aria-label={`New name for ${name}`}
      maxlength="100"
      disabled={busy}
      bind:value
      {@attach (input) => {
        input.focus();
        input.select();
      }}
      onkeydown={(event) => {
        if (event.key !== 'Escape') return;
        event.stopPropagation();
        void stop();
      }}
    />
    <Button type="submit" size="form" disabled={busy}>Save</Button>
    <Button
      variant="ghost"
      size="form"
      disabled={busy}
      onclick={() => void stop()}>Cancel</Button
    >
  </form>
{:else}
  <span class="contents" bind:this={pencil}>
    <Button
      variant="ghost"
      size="icon"
      aria-label={`Rename ${name}`}
      title="Rename"
      disabled={busy}
      onclick={() => {
        value = name;
        editing = true;
      }}><Pencil size={14} /></Button
    >
  </span>
  {@render children()}
{/if}
