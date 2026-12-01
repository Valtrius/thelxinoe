<script lang="ts">
  import {
    ChevronDown,
    ChevronUp,
    CircleAlert,
    CircleCheck,
    Pause,
    Play,
    X,
  } from '@lucide/svelte';
  import type { MediaChoice } from '../playback';
  import Button from '../ui/Button.svelte';
  import ProgressBar from '../ui/ProgressBar.svelte';
  import SectionIcon from '../ui/SectionIcon.svelte';
  import { copyChoice, deviceCopies } from './copies.svelte';
  import { copyProgress, transferStatus } from './status';
  import type { DeviceCopy } from './store';

  let { play }: { play: (choice: MediaChoice) => void } = $props();
  let expanded = $state(false);
  let confirming = $state<string>();
  // The copy whose confirmation was kept: its button takes the focus back.
  let refocus = $state<string>();
  const restore = (id: string) => (element: HTMLElement) => {
    if (refocus !== id) return;
    element.focus();
    refocus = undefined;
  };

  const unfinished = $derived(deviceCopies.unfinished);
  const current = $derived(
    unfinished.find((copy) => copy.media_id === deviceCopies.current) ??
      unfinished.find((copy) => !copy.paused) ??
      unfinished[0],
  );
  const queued = $derived(unfinished.filter((copy) => copy !== current));
  const finished = $derived(
    current || !deviceCopies.finished
      ? undefined
      : deviceCopies.get(deviceCopies.finished),
  );
  const progress = $derived(current ? copyProgress(current) : null);

  $effect(() => {
    if (!queued.length) expanded = false;
  });

  function cancel(copy: DeviceCopy) {
    if (copy.received) confirming = copy.media_id;
    else void deviceCopies.remove(copy.media_id);
  }
</script>

{#snippet row(copy: DeviceCopy)}
  <div class="grid min-w-0 flex-1 gap-0.5">
    <b class="truncate text-[13px] font-semibold">{copy.title}</b>
    <span class="truncate text-[11px] text-muted"
      >{transferStatus(
        copy,
        deviceCopies.holds[copy.media_id],
        copy === current ? deviceCopies.rate : null,
      )}</span
    >
  </div>
  {#if confirming === copy.media_id}
    <Button
      variant="danger"
      size="sm"
      aria-label={`Cancel saving ${copy.title}`}
      onclick={() => {
        confirming = undefined;
        void deviceCopies.remove(copy.media_id);
      }}>Cancel</Button
    >
    <Button
      variant="ghost"
      size="sm"
      {@attach (element) => element.focus()}
      onclick={() => {
        confirming = undefined;
        refocus = copy.media_id;
      }}>Keep</Button
    >
  {:else}
    {#if copy.paused}<Button
        variant="player"
        size="icon"
        class="size-8"
        aria-label={`Resume ${copy.title}`}
        title="Resume"
        onclick={() => void deviceCopies.resume(copy.media_id)}
        ><Play class="size-4" /></Button
      >{:else}<Button
        variant="player"
        size="icon"
        class="size-8"
        aria-label={`Pause ${copy.title}`}
        title="Pause"
        onclick={() => void deviceCopies.pause(copy.media_id)}
        ><Pause class="size-4" /></Button
      >{/if}
    <Button
      variant="player"
      size="icon"
      class="size-8"
      aria-label={`Cancel ${copy.title}`}
      title="Cancel"
      {@attach restore(copy.media_id)}
      onclick={() => cancel(copy)}><X class="size-4" /></Button
    >
  {/if}
{/snippet}

<section
  class="download-dock theme-dark relative min-h-0 border-t border-line-strong bg-background text-foreground"
  aria-label="Saving to device"
>
  {#if progress !== null}<ProgressBar
      value={progress}
      class="absolute inset-x-0 top-0 h-0.5"
    />{/if}
  {#if current}
    {#if expanded}<ul
        class="m-0 grid max-h-48 list-none overflow-y-auto border-b border-line p-0"
        aria-label="Queued"
      >
        {#each queued as copy (copy.media_id)}<li
            class="flex items-center gap-2 py-1.5 pr-2 pl-9"
          >
            {@render row(copy)}
          </li>{/each}
      </ul>{/if}
    <div class="flex items-center gap-2 py-2 pr-2 pl-3">
      <SectionIcon
        section="On this device"
        class="size-4 shrink-0 text-muted"
      />
      {@render row(current)}
      {#if queued.length}<Button
          variant="player"
          size="sm"
          aria-label={`${queued.length} more queued`}
          aria-expanded={expanded}
          onclick={() => (expanded = !expanded)}
          >+{queued.length}{#if expanded}<ChevronDown
              class="size-3.5"
            />{:else}<ChevronUp class="size-3.5" />{/if}</Button
        >{/if}
    </div>
  {:else if finished}
    <div class="flex items-center gap-2 py-2 pr-2 pl-3" role="status">
      {#if finished.state === 'complete'}<CircleCheck
          class="size-4 shrink-0 text-accent"
          aria-hidden="true"
        />{:else}<CircleAlert
          class="size-4 shrink-0 text-danger"
          aria-hidden="true"
        />{/if}
      <div class="grid min-w-0 flex-1 gap-0.5">
        <b class="truncate text-[13px] font-semibold">{finished.title}</b>
        <span
          class={[
            'truncate text-[11px]',
            finished.state === 'complete' ? 'text-muted' : 'text-danger',
          ]}
          >{finished.state === 'complete'
            ? 'Saved to this device'
            : finished.error}</span
        >
      </div>
      {#if finished.state === 'complete'}<Button
          variant="player"
          size="icon"
          class="size-8"
          aria-label={`Play ${finished.title}`}
          title="Play"
          onclick={() => play(copyChoice(finished))}
          ><Play class="size-4" /></Button
        >{/if}
    </div>
  {/if}
</section>
