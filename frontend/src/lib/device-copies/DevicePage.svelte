<script lang="ts">
  import { HardDriveDownload, Play, Trash2 } from '@lucide/svelte';
  import type { MediaChoice } from '../playback';
  import { formatBytes } from '../providers/utils';
  import Button from '../ui/Button.svelte';
  import ProgressBar from '../ui/ProgressBar.svelte';
  import SettingRow from '../ui/SettingRow.svelte';
  import Switch from '../ui/Switch.svelte';
  import { emptyClass } from '../ui/styles';
  import CopyArtwork from './CopyArtwork.svelte';
  import { copyChoice, deviceCopies } from './copies.svelte';
  import { copyProgress, copyStatus } from './status';

  let { play }: { play: (choice: MediaChoice) => void } = $props();
  let confirming = $state<string>();
  // The copy whose confirmation was kept: its button takes the focus back.
  let refocus = $state<string>();
  const restore = (id: string) => (element: HTMLElement) => {
    if (refocus !== id) return;
    element.focus();
    refocus = undefined;
  };
</script>

<div class="mx-auto grid max-w-240 gap-5">
  {#if deviceCopies.items.length}
    <ul class="m-0 grid list-none border border-line bg-surface p-0">
      {#each deviceCopies.items as copy (copy.media_id)}
        {@const progress = copyProgress(copy)}
        <li
          class="flex items-center gap-4 border-t border-line px-4 py-3 first:border-t-0 compact:gap-3 compact:px-3"
        >
          <CopyArtwork id={copy.media_id} stored={Boolean(copy.artwork)} />
          <div class="grid min-w-0 flex-1 gap-1">
            <strong class="truncate text-[13px] font-[550]">{copy.title}</strong
            >
            {#if copy.detail}<span class="truncate text-xs text-muted"
                >{copy.detail}</span
              >{/if}
            <span
              class={[
                'text-[11px]',
                copy.state === 'failed' ? 'text-danger' : 'text-muted',
              ]}>{copyStatus(copy, deviceCopies.holds[copy.media_id])}</span
            >
            {#if progress !== null}<ProgressBar
                value={progress}
                label={`${copy.title} download`}
                class="mt-1"
              />{/if}
          </div>
          <div class="flex shrink-0 items-center gap-1">
            {#if confirming === copy.media_id}
              <Button
                variant="danger"
                size="sm"
                onclick={() => {
                  confirming = undefined;
                  void deviceCopies.remove(copy.media_id);
                }}>Delete</Button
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
              {#if copy.state === 'complete'}<Button
                  variant="ghost"
                  size="icon"
                  aria-label={`Play ${copy.title}`}
                  title="Play"
                  onclick={() => play(copyChoice(copy))}
                  ><Play class="size-4" /></Button
                >{/if}
              <Button
                variant="ghost"
                size="icon"
                aria-label={`Delete ${copy.title} from this device`}
                title="Delete from this device"
                {@attach restore(copy.media_id)}
                onclick={() => (confirming = copy.media_id)}
                ><Trash2 class="size-4" /></Button
              >
            {/if}
          </div>
        </li>
      {/each}
    </ul>
  {:else}
    <div class={emptyClass}>
      <HardDriveDownload class="size-8" aria-hidden="true" />
      <h2>Nothing saved on this device</h2>
      <p>
        Movies, episodes and YouTube videos have Save to device in their menu.
      </p>
    </div>
  {/if}
  <section
    class="border border-line bg-surface"
    aria-labelledby="copies-storage"
  >
    <h2
      id="copies-storage"
      class="m-0 px-5.5 pt-4 pb-1 text-[15px] font-semibold tracking-[-0.01em] compact:px-4"
    >
      Storage
    </h2>
    {#if deviceCopies.usage}
      <SettingRow label="Used on this device">
        <span class="text-xs text-muted"
          >{formatBytes(deviceCopies.usage.used)} of {formatBytes(
            deviceCopies.usage.quota,
          )}</span
        >
      </SettingRow>
    {/if}
    {#if deviceCopies.knowsConnection}
      <SettingRow label="Download over mobile data" for="copies-mobile-data">
        <Switch
          id="copies-mobile-data"
          checked={deviceCopies.settings.mobileData}
          onCheckedChange={(mobileData) =>
            deviceCopies.updateSettings({ mobileData })}
        />
      </SettingRow>
    {/if}
    <SettingRow label="Delete copies once watched" for="copies-delete-watched">
      <Switch
        id="copies-delete-watched"
        checked={deviceCopies.settings.deleteWatched}
        onCheckedChange={(deleteWatched) =>
          deviceCopies.updateSettings({ deleteWatched })}
      />
    </SettingRow>
  </section>
</div>
