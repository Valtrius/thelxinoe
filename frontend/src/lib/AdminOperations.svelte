<script lang="ts">
  import { formatTimestamp } from './display.svelte';
  import { LoaderCircle } from '@lucide/svelte';
  import { api } from './api';
  import { pageData } from './page-data.svelte';
  import { formatBytes } from './providers/utils';
  import Button from './ui/Button.svelte';
  import LoadingSpinner from './ui/LoadingSpinner.svelte';
  import SettingsCard from './ui/SettingsCard.svelte';
  import SettingRow from './ui/SettingRow.svelte';
  import StatusChip from './ui/StatusChip.svelte';
  import {
    cardBlockClass,
    groupHeadingClass,
    statGridClass,
    statTileClass,
  } from './ui/styles';
  type Usage = { bytes: number; free_bytes: number; partial: boolean };
  type Dashboard = {
    storage: {
      state: Usage;
      cache: Usage;
      media: { free_bytes: number; total_bytes: number } | null;
    };
    support: {
      items: {
        id: string;
        kind: string;
        problem: boolean;
        unavailable?: boolean;
        rate?: number;
        paused?: boolean;
        remaining_mb?: number;
        queue_count?: number;
        health_count?: number;
      }[];
      checked_at?: number;
    };
    playback: {
      id: string;
      user: string;
      title: string;
      mode: string;
      state: string;
    }[];
    errors: { id: string; kind: string; at: number }[];
    services: {
      kind: string;
      version: string;
      healthy: boolean;
      checked_at: number;
    }[];
  };
  type Device = { id: string; user: string; name: string; transport: string };
  // Measuring the server's folders can take seconds, so the page shows
  // without the overview.
  const overview = pageData({
    load: (_key, signal) =>
      api<Dashboard>('/admin/operations', 'GET', undefined, signal),
    every: 30_000,
    background: true,
  });
  const connected = pageData({
    load: (_key, signal) =>
      api<{ items: Device[] }>('/admin/devices', 'GET', undefined, signal),
    every: 30_000,
  });
  const data = $derived(overview.value);
  const devices = $derived(connected.value?.items);
  const busy = $derived(overview.loading || connected.loading);
  let failure = $state('');
  const error = $derived(failure || overview.error || connected.error);
  async function load() {
    failure = '';
    await Promise.all([overview.refresh(), connected.refresh()]);
  }
  async function diagnostics() {
    try {
      const value = await api('/admin/diagnostics');
      const link = document.createElement('a');
      link.href = URL.createObjectURL(
        new Blob([JSON.stringify(value, null, 2)], {
          type: 'application/json',
        }),
      );
      link.download = 'thelxinoe-diagnostics.json';
      link.click();
      setTimeout(() => URL.revokeObjectURL(link.href), 1000);
    } catch (e) {
      failure = String(e);
    }
  }
</script>

<SettingsCard
  id="server-overview"
  aria-label="Administration overview"
  aria-busy={busy}
  title="Administration overview"
  description="Storage, media services and what the server is doing right now. Refreshes every 30 seconds."
>
  {#snippet actions()}
    {#if busy && data}
      <span
        role="status"
        aria-label="Loading administration overview"
        class="text-muted"
      >
        <LoaderCircle
          size={16}
          class="animate-spin motion-reduce:animate-none"
          aria-hidden="true"
        />
        <span class="sr-only">Loading administration overview</span>
      </span>
    {/if}
    <Button
      variant="secondary"
      size="form"
      disabled={busy}
      onclick={() => void load()}>Refresh health</Button
    >
  {/snippet}
  {#if error}<p role="alert" class="m-0 {cardBlockClass} text-xs text-danger">
      {error}
    </p>{/if}
  {#if data}
    <section>
      <h3 class={groupHeadingClass}>Storage</h3>
      <div class="{statGridClass} pt-2">
        {#each ['state', 'cache'] as key (key)}{@const usage =
            data.storage[key as 'state' | 'cache']}
          <div class={statTileClass}>
            <strong
              >{formatBytes(usage.bytes)}{usage.partial ? ' +' : ''}</strong
            ><small>{key} used · {formatBytes(usage.free_bytes)} free</small>
          </div>{/each}
        <div class={statTileClass}>
          {#if data.storage.media}
            <strong>{formatBytes(data.storage.media.free_bytes)}</strong><small
              >media free · {formatBytes(data.storage.media.total_bytes)} total</small
            >
          {:else}<strong>—</strong><small>media unavailable</small>{/if}
        </div>
      </div>
    </section>
    <section>
      <h3 class={groupHeadingClass}>Media services</h3>
      <div class="divide-y divide-line">
        {#each data.services as service (service.kind)}
          <SettingRow
            label={service.kind}
            description={`${service.healthy ? 'Last check passed' : 'Needs attention'} · ${formatTimestamp(service.checked_at)}`}
          >
            <StatusChip tone={service.healthy ? 'ok' : 'bad'}
              >{service.healthy ? 'Healthy' : 'Attention'}</StatusChip
            >
          </SettingRow>
        {:else}<p class="m-0 {cardBlockClass} pt-2 text-xs text-muted">
            No media services configured.
          </p>{/each}
      </div>
    </section>
    <section>
      <h3 class={groupHeadingClass}>Downloads and indexers</h3>
      <div class="divide-y divide-line">
        {#each data.support.items as service (service.id)}
          <SettingRow
            label={service.kind}
            description={service.unavailable
              ? 'Unavailable'
              : service.problem
                ? 'Needs attention'
                : service.kind === 'nzbget'
                  ? `${service.queue_count ?? 0} queued · ${((service.rate ?? 0) / 1024 ** 2).toFixed(2)} MB/s${service.paused ? ' · Paused' : ''}`
                  : 'Health check passed'}
          >
            <StatusChip
              tone={service.unavailable
                ? 'neutral'
                : service.problem
                  ? 'bad'
                  : service.paused
                    ? 'warn'
                    : 'ok'}
              >{service.unavailable
                ? 'Unavailable'
                : service.problem
                  ? 'Attention'
                  : service.paused
                    ? 'Paused'
                    : 'Healthy'}</StatusChip
            >
          </SettingRow>
        {:else}<p class="m-0 {cardBlockClass} pt-2 text-xs text-muted">
            No download or indexer services configured.
          </p>{/each}
      </div>
    </section>
    <section>
      <h3 class={groupHeadingClass}>Active playback and transcodes</h3>
      <div class="divide-y divide-line">
        {#each data.playback as session (session.id)}
          <SettingRow
            label={session.title}
            description={`${session.user} · ${session.mode} · ${session.state}`}
          />
        {:else}<p class="m-0 {cardBlockClass} pt-2 text-xs text-muted">
            No active playback.
          </p>{/each}
      </div>
    </section>
    <section>
      <h3 class={groupHeadingClass}>Recent failures</h3>
      <div class="divide-y divide-line">
        {#each data.errors as item (item.id)}
          <SettingRow label={item.kind} description={formatTimestamp(item.at)}>
            <StatusChip tone="bad">Failed</StatusChip>
          </SettingRow>
        {:else}<p class="m-0 {cardBlockClass} pt-2 text-xs text-muted">
            No failed jobs.
          </p>{/each}
      </div>
    </section>
  {:else if busy}
    <LoadingSpinner
      label="Loading administration overview"
      size={24}
      class="min-h-40"
    />
  {/if}
</SettingsCard>
<SettingsCard id="server-diagnostics" title="Diagnostics">
  <SettingRow
    label="Export redacted diagnostics"
    description="Diagnostics include version, database checks and job counts. Credentials, paths and viewing history are excluded."
  >
    <Button variant="secondary" size="form" onclick={() => void diagnostics()}
      >Export redacted diagnostics</Button
    >
  </SettingRow>
</SettingsCard>
<SettingsCard
  id="server-devices"
  title="All sessions"
  description="Sessions across every user on this server."
>
  {#each devices ?? [] as device (device.id)}
    <SettingRow
      label={`${device.user} · ${device.name}`}
      description={device.transport}
    >
      <Button
        variant="ghost"
        size="form"
        onclick={async () => {
          try {
            await api(`/auth/sessions/${device.id}`, 'DELETE');
            await load();
          } catch (e) {
            failure = String(e);
          }
        }}>Revoke access</Button
      >
    </SettingRow>
  {:else}
    <p class="m-0 {cardBlockClass} text-xs text-muted">
      {devices ? 'No sessions.' : 'Loading sessions…'}
    </p>
  {/each}
</SettingsCard>
