<script lang="ts">
  import { api } from '../api';
  import { pageData } from '../page-data.svelte';
  import RecyclarrConfiguration from './RecyclarrConfiguration.svelte';
  import AutoSaveForm from '../ui/AutoSaveForm.svelte';
  import FormField from '../ui/FormField.svelte';
  import Switch from '../ui/Switch.svelte';
  import Button from '../ui/Button.svelte';
  import Notice from '../ui/Notice.svelte';
  import { formControlClass } from '../ui/styles';

  type Snapshot = {
    settings: { provision_id: string; paused: boolean; hour: number } | null;
    runs: { id: string; state: string; error: string | null }[];
    timezone: string;
  };
  let error = $state(''),
    busy = $state(false),
    loaded = $state(false),
    schedule = $state({ paused: false, hour: 4 });
  let feedbackRun = '';
  const recyclarr = pageData({
    load: async (_key, signal) => {
      const next = await api<Snapshot>(
        '/admin/recyclarr',
        'GET',
        undefined,
        signal,
      );
      if (!loaded && next.settings) {
        schedule = { paused: next.settings.paused, hour: next.settings.hour };
        loaded = true;
      }
      const run = next.runs.find((run) => run.id === feedbackRun);
      if (run && !['queued', 'running', 'retrying'].includes(run.state)) {
        busy = false;
        feedbackRun = '';
        error =
          run.error ??
          (run.state === 'complete'
            ? ''
            : 'Sync did not finish. Retry the sync.');
      }
      return next;
    },
    // Run, configuration and stack events bump it.
    stale: 'settings',
  });
  const snapshot = $derived(recyclarr.value);
  async function sync() {
    busy = true;
    error = '';
    try {
      const queued = await api<{ id: string }>(
        '/admin/recyclarr/sync',
        'POST',
        {},
      );
      feedbackRun = queued.id;
      await recyclarr.refresh();
    } catch (caught) {
      busy = false;
      error = String(caught);
    }
  }
</script>

<section
  class="settings-section grid gap-4"
  aria-label="Recyclarr guide configuration"
>
  <div class="flex flex-wrap items-center justify-between gap-3">
    <strong class="text-xs">TRaSH Guides</strong>
    <Button size="form" loading={busy} onclick={() => void sync()}
      >Sync now</Button
    >
  </div>
  {#if error || recyclarr.error}<Notice tone="danger" role="alert"
      >{error || recyclarr.error}</Notice
    >{/if}
  {#if loaded && snapshot?.settings}
    <RecyclarrConfiguration provisionId={snapshot.settings.provision_id} />
    <AutoSaveForm
      value={schedule}
      label="Daily guide sync"
      class="grid gap-3"
      onsave={async (value) => {
        await api('/admin/recyclarr/schedule', 'POST', value);
        await recyclarr.refresh();
      }}
      onRevert={(value) => {
        schedule = value;
      }}
    >
      <Switch bind:checked={schedule.paused} size="sm"
        >Pause automatic sync</Switch
      >
      <FormField
        >Daily sync hour ({snapshot.timezone})<select
          class={formControlClass}
          bind:value={schedule.hour}
        >
          {#each Array.from({ length: 24 }, (_, i) => i) as hour (hour)}<option
              value={hour}>{String(hour).padStart(2, '0')}:00</option
            >{/each}
        </select></FormField
      >
    </AutoSaveForm>
  {/if}
</section>
