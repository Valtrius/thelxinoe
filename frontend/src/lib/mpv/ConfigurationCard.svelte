<script lang="ts">
  import { open } from '@tauri-apps/plugin-dialog';
  import { Check } from '@lucide/svelte';
  import { onMount, tick } from 'svelte';
  import ConfirmDialog from '../providers/components/ui/ConfirmDialog.svelte';
  import {
    toolsApi,
    type ToolsSnapshot,
    type ToolView,
  } from '../providers/tools-api';
  import {
    displayToolPath,
    executableSelectionKey,
  } from '../providers/tools-presentation';
  import { toolsState } from '../providers/tools-state';
  import Button from '../ui/Button.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import {
    cardBlockClass,
    formControlClass,
    groupHeadingClass,
  } from '../ui/styles';
  import { MpvConfiguration } from './configuration.svelte';
  import FilesEditor from './FilesEditor.svelte';
  import SettingField from './SettingField.svelte';
  import { mpvSettings, searchSettings } from './settings';

  let { snapshot, mpv }: { snapshot: ToolsSnapshot; mpv: ToolView } = $props();

  const configuration = new MpvConfiguration();
  let card: HTMLDivElement;
  let editing = $state(false);
  let file = $state('mpv.conf');
  let query = $state('');
  let limit = $state(40);
  let importing = $state<string | null>(null);
  let confirming = $state(false);
  let replaced = $state(0);

  const executable = $derived(executableSelectionKey(mpv));
  const busy = $derived(Boolean($toolsState.pending.configuration));
  const found = $derived(
    query.trim() ? searchSettings(query, configuration.options) : null,
  );
  $effect(() => {
    if (query.trim() && executable) void configuration.loadOptions(executable);
  });

  onMount(() => void configuration.load());

  export async function edit(name: string) {
    file = name;
    editing = true;
    await tick();
    card.scrollIntoView({ block: 'nearest' });
  }

  async function chooseFolder() {
    const path = await open({
      directory: true,
      multiple: false,
      title: 'Choose an MPV configuration',
      defaultPath: importing ?? undefined,
    }).catch((caught: unknown) => toolsState.report('mpv', caught));
    if (typeof path !== 'string') return;
    importing = path;
    toolsState.clearError('configuration');
    confirming = true;
  }

  function startImport() {
    toolsState.clearError('configuration');
    importing = snapshot.ownConfiguration;
    if (importing) confirming = true;
    else void chooseFolder();
  }

  async function replace(action: () => Promise<void>, label: string) {
    const done = await toolsState.trackSave(
      toolsState.run('configuration', action, label),
    );
    if (!done) return;
    confirming = false;
    replaced += 1;
    await configuration.load();
  }
</script>

<svelte:window onfocus={() => void configuration.load()} />

<div bind:this={card} class="min-w-0 scroll-mt-14">
  <SettingsCard title="Settings">
    {#snippet actions()}
      {#if configuration.saved}<span
          class="inline-flex items-center gap-1.5 text-[11px] text-muted"
          role="status"
          ><Check
            size={13}
            class="text-success"
            aria-hidden="true"
          />Saved</span
        >{/if}
      {#if snapshot.canUndoImport}<Button
          variant="ghost"
          size="sm"
          disabled={busy}
          onclick={() =>
            void replace(toolsApi.undoImport, 'Undoing the import…')}
          >Undo import</Button
        >{/if}
      <Button
        variant="secondary"
        size="sm"
        disabled={busy}
        onclick={startImport}>Import…</Button
      >
      <Button
        variant="secondary"
        size="sm"
        onclick={() => {
          editing = !editing;
          if (!editing) void configuration.load();
        }}>{editing ? 'Back to settings' : 'Edit files'}</Button
      >
    {/snippet}
    {#if editing}
      {#key replaced}<FilesEditor
          bind:file
          onSaved={() => void configuration.load()}
        />{/key}
    {:else if configuration.loadError}
      <div class={[cardBlockClass, 'flex flex-wrap items-center gap-3']}>
        <p class="m-0 min-w-0 flex-1 text-xs text-danger" role="alert">
          {configuration.loadError}
        </p>
        <Button
          variant="secondary"
          size="sm"
          onclick={() => void configuration.load()}>Retry</Button
        >
      </div>
    {:else}
      <div class={cardBlockClass}>
        <input
          class={formControlClass}
          type="search"
          placeholder="Search all MPV options"
          aria-label="Search all MPV options"
          bind:value={query}
          oninput={() => (limit = 40)}
        />
      </div>
      {#if found}
        {#each found.settings as setting (setting.name)}
          <SettingField
            {configuration}
            {setting}
            group={setting.group}
            editFile={() => void edit('mpv.conf')}
          />
        {/each}
        {#each found.options.slice(0, limit) as option (option.name)}
          <SettingField
            {configuration}
            {option}
            editFile={() => void edit('mpv.conf')}
          />
        {/each}
        {#if configuration.optionsError}
          <p class={[cardBlockClass, 'm-0 text-xs text-danger']} role="alert">
            {configuration.optionsError}
          </p>
        {:else if !configuration.options.length}
          <p class={[cardBlockClass, 'm-0 text-xs text-muted']} role="status">
            Loading all options…
          </p>
        {:else if found.options.length > limit}
          <div class={cardBlockClass}>
            <Button variant="ghost" size="sm" onclick={() => (limit += 100)}
              >Show more</Button
            >
          </div>
        {:else if !found.settings.length && !found.options.length}
          <p class={[cardBlockClass, 'm-0 text-xs text-muted']} role="status">
            No option matches.
          </p>
        {/if}
      {:else if configuration.loaded}
        {#each mpvSettings as group (group.title)}
          <div>
            <h3 class={groupHeadingClass}>{group.title}</h3>
            <div class="divide-y divide-line">
              {#each group.settings as setting (setting.name)}
                <SettingField
                  {configuration}
                  {setting}
                  editFile={() => void edit('mpv.conf')}
                />
              {/each}
            </div>
          </div>
        {/each}
      {/if}
    {/if}
  </SettingsCard>
</div>

<ConfirmDialog
  open={confirming}
  eyebrow="MPV"
  title="Replace this configuration?"
  message="Your settings, scripts and plugin choices are replaced with the ones in:"
  confirmLabel="Import"
  {busy}
  error={confirming ? ($toolsState.errors.configuration ?? '') : ''}
  onConfirm={() => {
    const path = importing;
    if (path)
      void replace(
        () => toolsApi.importConfig(path),
        'Importing the configuration…',
      );
  }}
  onCancel={() => (confirming = false)}
>
  <p class="mt-3 mb-0 font-mono text-xs wrap-anywhere">
    {displayToolPath(importing)}
  </p>
  <Button
    variant="ghost"
    size="sm"
    class="mt-2 -ml-2.5"
    disabled={busy}
    onclick={() => void chooseFolder()}>Another folder…</Button
  >
</ConfirmDialog>
