<script lang="ts">
  import ContentSkeleton from './ui/ContentSkeleton.svelte';
  import { api } from './api';
  import { pageData } from './page-data.svelte';
  import AutoDeletePolicy, {
    type Policy,
    type VideoUsage,
  } from './AutoDeletePolicy.svelte';
  import Button from './ui/Button.svelte';
  type Settings = {
    policies: Policy[];
    users: { id: string; username: string }[];
    video_usage?: VideoUsage;
  };
  // Edited here, so only the first read fills them.
  let policies = $state<Policy[]>([]);
  const settings = pageData<Settings>({
    load: (_key, signal, shown) =>
      api<Settings>('/admin/retention', 'GET', undefined, signal).then(
        (result) => {
          if (!shown) policies = result.policies;
          return result;
        },
      ),
    // Auto-delete and download events bump it.
    stale: 'settings',
  });
  const users = $derived(settings.value?.users ?? []);
  const usage = $derived(
    settings.value?.video_usage ?? {
      unpinned_bytes: 0,
      pinned_bytes: 0,
      waiting: 0,
    },
  );
</script>

{#if settings.error}
  <div class="col-span-full flex flex-wrap items-center gap-3">
    <p class="m-0 text-xs text-danger" role="alert">{settings.error}</p>
    <Button
      variant="secondary"
      size="form"
      disabled={settings.loading}
      onclick={settings.refresh}>Retry</Button
    >
  </div>
{/if}
{#if !settings.value && settings.loading}
  <ContentSkeleton
    label="Loading auto-delete settings"
    variant="settings"
    class="col-span-full"
  />
{/if}
{#if policies.some((policy) => policy.domain !== 'videos')}
  <!-- Movies and show seasons are symmetric, so they share a row. -->
  <div class="settings-pair col-span-full">
    {#each policies as policy, i (policy.domain)}
      {#if policy.domain !== 'videos'}
        <AutoDeletePolicy
          bind:policy={policies[i]}
          {users}
          {usage}
          onSave={(value) =>
            api(`/admin/retention/policy/${policy.domain}`, 'POST', value)}
        />
      {/if}
    {/each}
  </div>
{/if}
{#each policies as policy, i (policy.domain)}
  {#if policy.domain === 'videos'}
    <AutoDeletePolicy
      bind:policy={policies[i]}
      {users}
      {usage}
      onSave={(value) =>
        api(`/admin/retention/policy/${policy.domain}`, 'POST', value)}
    />
  {/if}
{/each}
