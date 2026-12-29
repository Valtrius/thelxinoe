<script lang="ts">
  import { tick } from 'svelte';
  import { FileCode } from '@lucide/svelte';
  import { api } from '../api';
  import { pageData } from '../page-data.svelte';
  import Button from '../ui/Button.svelte';
  import type {
    RecyclarrConfiguration,
    YamlFiles,
  } from './recyclarr-configuration';
  let {
    provisionId,
  }: {
    provisionId: string;
  } = $props();
  let opening = $state(false);
  let editor = $state(false),
    review = $state(false),
    candidate = $state(false),
    draft = $state<YamlFiles | undefined>();
  let Editor = $state<
    (typeof import('./RecyclarrYamlModal.svelte'))['default'] | null
  >(null);
  let Review = $state<
    (typeof import('./RecyclarrConfigurationReview.svelte'))['default'] | null
  >(null);
  const saved = pageData({
    load: (_key, signal) =>
      api<RecyclarrConfiguration>(
        '/admin/recyclarr/configuration',
        'GET',
        undefined,
        signal,
      ),
    // Configuration saves and service connection changes bump it.
    stale: 'settings',
    // An open editor or review keeps the configuration it started from.
    motion: {
      commit: (apply) => {
        if (!editor && !review) apply();
      },
    },
  });
  const configuration = $derived(saved.value);
  let opener: HTMLElement | null = null;
  function close() {
    editor = false;
    review = false;
    void tick().then(() => {
      if (opener?.isConnected) opener.focus();
    });
    void saved.refresh();
  }
  async function open(
    mode: 'editor' | 'defaults' | 'candidate',
    files?: YamlFiles,
    candidateDraft = false,
  ) {
    const standalone = !editor && !review;
    if (standalone && document.activeElement instanceof HTMLElement)
      opener = document.activeElement;
    opening = true;
    saved.error = '';
    try {
      if (standalone) await saved.refresh();
      if (!configuration || saved.error) return;
      candidate = mode === 'candidate' || candidateDraft;
      draft = files;
      if (mode === 'editor') {
        Editor = (await import('./RecyclarrYamlModal.svelte')).default;
        review = false;
        editor = true;
      } else {
        Review = (await import('./RecyclarrConfigurationReview.svelte'))
          .default;
        editor = false;
        review = true;
      }
    } catch (caught) {
      saved.error = String(caught);
    } finally {
      opening = false;
    }
  }
</script>

<div class="grid gap-2 border-t border-line pt-4">
  <div class="flex flex-wrap items-center justify-between gap-3">
    <div>
      <h3 class="text-xs font-semibold">Configuration</h3>
      <p class="mt-1 text-xs text-muted">
        {configuration
          ? configuration.mode === 'defaults'
            ? 'Defaults'
            : 'Customized'
          : 'Loading configuration…'}
      </p>
    </div>
    <div class="flex flex-wrap gap-2">
      {#if configuration?.candidate}<Button
          size="form"
          variant="secondary"
          disabled={configuration.busy}
          onclick={() => void open('candidate')}
          >Review update configuration</Button
        >{/if}{#if configuration?.mode === 'customized'}<Button
          size="form"
          variant="secondary"
          disabled={configuration.busy}
          onclick={() => void open('defaults')}>Review defaults</Button
        >{/if}<Button
        size="form"
        loading={opening}
        disabled={configuration?.busy}
        onclick={() => void open('editor')}
        ><FileCode size={14} />Edit YAML</Button
      >
    </div>
  </div>
  {#if configuration?.busy}<p class="text-[11px] text-muted" role="status">
      Sync in progress. Editing is available when it finishes.
    </p>{/if}
  {#if configuration?.mode === 'defaults'}<p class="text-[11px] text-muted">
      Defaults change with Recyclarr service updates.
    </p>{/if}
  {#if saved.error}<p class="text-xs text-danger" role="alert">
      {saved.error}
      <button
        type="button"
        class="underline underline-offset-2"
        onclick={() => void saved.refresh()}>Retry</button
      >
    </p>{/if}
</div>
{#if editor && Editor && configuration}<Editor
    initial={configuration}
    {draft}
    {candidate}
    onClose={close}
    onUpdate={(value) => saved.set(value)}
  />{/if}
{#if review && Review && configuration}<Review
    {configuration}
    {candidate}
    {provisionId}
    onClose={close}
    onUpdate={(value) => saved.set(value)}
    onEdit={(files, candidate) => void open('editor', files, candidate)}
  />{/if}
