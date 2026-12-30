<script lang="ts">
  import { api } from '../api';
  import { pageData } from '../page-data.svelte';
  import { settingsPages } from '../pages';
  import { formatBytes } from '../providers/utils';
  import Notice from '../ui/Notice.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import Skeleton from '../ui/Skeleton.svelte';
  import { cardBlockClass, statGridClass, statTileClass } from '../ui/styles';

  type Health = {
    version: string;
    controller: boolean;
    media_free_bytes: number | null;
  };
  // Health waits on the Docker controller; the tiles show their own loading.
  const status = pageData({
    load: (_key, signal) =>
      api<Health>('/admin/health', 'GET', undefined, signal),
    stale: 'settings',
    background: true,
  });
  const health = $derived(status.value);
  const loaded = $derived(!!health || !status.loading);
</script>

<SettingsCard
  id="server-status"
  aria-label="Server status"
  title="Server status"
  description="Installed version, update availability and controller health."
>
  <div class={statGridClass}>
    <div class={statTileClass}>
      {#await settingsPages.ProductVersion()}<Skeleton
          class="h-6 w-24"
        />{:then { default: ProductVersion }}<ProductVersion
          installed={health?.version ?? '—'}
        />{:catch caught}<Notice variant="error" role="alert" class="mb-0"
          >{String(caught)}</Notice
        >{/await}
    </div>
    <div class={statTileClass}>
      {#if !loaded}<Skeleton class="h-6 w-24" />{:else}<strong
          >{health?.controller ? 'Connected' : 'Unavailable'}</strong
        >{/if}
      <small>Docker controller</small>
    </div>
    <div class={statTileClass}>
      {#if !loaded}<Skeleton class="h-6 w-24" />{:else}<strong
          >{health?.media_free_bytes == null
            ? '—'
            : formatBytes(health.media_free_bytes)}</strong
        >{/if}
      <small>Media space available</small>
    </div>
  </div>
  {#if status.error}<div class={cardBlockClass}>
      <Notice variant="error" role="alert" class="mb-0">{status.error}</Notice>
    </div>{/if}
</SettingsCard>
