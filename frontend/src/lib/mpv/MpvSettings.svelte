<script lang="ts">
  import { onMount } from 'svelte';
  import Button from '../ui/Button.svelte';
  import ContentSkeleton from '../ui/ContentSkeleton.svelte';
  import Notice from '../ui/Notice.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import { activeToolPackage } from '../providers/tools-presentation';
  import { toolsState } from '../providers/tools-state';
  import ConfigurationCard from './ConfigurationCard.svelte';
  import PlayerCard, { installLabel } from './PlayerCard.svelte';
  import PluginsCard from './PluginsCard.svelte';

  let configurationCard = $state<ConfigurationCard>();
  const snapshot = $derived($toolsState.snapshot);
  const mpv = $derived(snapshot?.tools.find((tool) => tool.id === 'mpv'));
  const managed = $derived(
    mpv?.preference.source === 'managed' &&
      Boolean(activeToolPackage(mpv)) &&
      $toolsState.pending.mpv !== installLabel,
  );

  onMount(() => {
    void toolsState
      .refresh()
      .then(() => {
        if (mpv && !mpv.diagnostic) void toolsState.check('mpv');
      })
      .catch(() => {});
  });
</script>

{#if snapshot && mpv}
  <PlayerCard {snapshot} {mpv} />
  {#if managed}
    <PluginsCard
      {snapshot}
      edit={(file) => void configurationCard?.edit(file)}
    />
    <ConfigurationCard bind:this={configurationCard} {snapshot} {mpv} />
  {/if}
{:else}
  <SettingsCard title="Player" padded>
    {#if $toolsState.loadError}
      <Notice variant="error" class="mb-3" role="alert"
        >{$toolsState.loadError}</Notice
      >
      <Button
        variant="secondary"
        onclick={() => void toolsState.refresh().catch(() => {})}>Retry</Button
      >
    {:else}<ContentSkeleton
        label="Loading settings"
        variant="settings"
        count={2}
      />{/if}
  </SettingsCard>
{/if}
