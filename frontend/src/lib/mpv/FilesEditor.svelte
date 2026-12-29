<script lang="ts">
  import { onDestroy, untrack } from 'svelte';
  import { LatestRequest } from '../latest-request';
  import { normalizeError } from '../providers/api';
  import {
    discardSavedMpvDraft,
    mpvConfigFiles,
    mpvDrafts,
    restoreMpvDraft,
  } from '../providers/mpv-config';
  import { toolsApi, type ConfigDocument } from '../providers/tools-api';
  import { toolsState } from '../providers/tools-state';
  import Button from '../ui/Button.svelte';
  import { cardBlockClass, formControlClass } from '../ui/styles';

  let { file = $bindable(), onSaved }: { file: string; onSaved: () => void } =
    $props();

  let files = $state<string[]>([]);
  let document = $state<ConfigDocument | null>(null);
  let text = $state('');
  let revision = $state('');
  let error = $state('');
  let saving = $state(false);
  const loads = new LatestRequest();

  const conflict = $derived(
    document !== null && revision !== document.revision,
  );
  const dirty = $derived(
    document !== null && (text !== document.text || conflict),
  );
  const shown = $derived(files.includes(file) ? files : [...files, file]);
  const shortName = (name: string) => name.replace('script-opts/', '');

  function keepDraft() {
    if (!document) return;
    if (dirty) mpvDrafts.set(document.name, { text, revision });
    else mpvDrafts.delete(document.name);
  }

  async function load(name: string) {
    keepDraft();
    const current = loads.begin();
    try {
      const [loaded, available] = await Promise.all([
        toolsApi.read(name),
        toolsApi.files(),
      ]);
      if (!current()) return;
      const draft = restoreMpvDraft(loaded, mpvDrafts.get(name));
      document = loaded;
      ({ text, revision } = draft);
      files = mpvConfigFiles(available, mpvDrafts);
      error = '';
    } catch (caught) {
      if (current()) error = normalizeError(caught).message;
    }
  }

  $effect(() => {
    const name = file;
    untrack(() => void load(name));
  });
  onDestroy(() => {
    keepDraft();
    loads.invalidate();
  });

  function discard() {
    if (!document) return;
    ({ text, revision } = document);
    mpvDrafts.delete(document.name);
    error = '';
  }

  async function save() {
    if (!document) return;
    const { name } = document;
    // Saving over a conflict is the choice the button then offers.
    const expected = document.revision;
    const submitted = { text, revision };
    saving = true;
    error = '';
    try {
      const saved = await toolsApi.save(name, text, expected);
      discardSavedMpvDraft(mpvDrafts, name, submitted);
      if (document?.name === name) {
        document = saved;
        revision = saved.revision;
        if (text === submitted.text) text = saved.text;
      }
      onSaved();
      return true;
    } catch (caught) {
      const { message } = normalizeError(caught);
      if (document?.name === name) {
        // Another program may have written the file since it was read.
        await load(name);
        if (!conflict) error = message;
      }
      return false;
    } finally {
      saving = false;
    }
  }
</script>

<div
  class={[
    cardBlockClass,
    'grid grid-cols-[11rem_minmax(0,1fr)] gap-4 compact:grid-cols-1',
  ]}
>
  <nav
    aria-label="Files"
    class="flex min-w-0 flex-col compact:flex-row compact:overflow-x-auto"
  >
    {#each shown as name (name)}
      <button
        type="button"
        aria-current={name === file ? 'true' : undefined}
        class="border-l-2 border-transparent px-2.5 py-1.5 text-left font-mono text-[11px] whitespace-nowrap text-muted transition-colors hover:text-foreground aria-[current]:border-accent aria-[current]:bg-accent-soft aria-[current]:text-accent compact:border-b-2 compact:border-l-0"
        onclick={() => (file = name)}
        >{shortName(
          name,
        )}{#if name === document?.name ? dirty : mpvDrafts.has(name)}<span
            aria-label=" (not saved)"
          >
            •</span
          >{/if}</button
      >
    {/each}
  </nav>
  <div class="grid min-w-0 gap-3">
    <textarea
      class={[
        formControlClass,
        'h-96 resize-y font-mono text-xs leading-relaxed',
      ]}
      aria-label={shortName(file)}
      spellcheck="false"
      autocapitalize="off"
      disabled={document?.name !== file}
      bind:value={text}
      onkeydown={(event) => {
        if (event.key !== 's' || !(event.ctrlKey || event.metaKey)) return;
        event.preventDefault();
        if (dirty && !saving) void toolsState.trackSave(save().then(Boolean));
      }}></textarea>
    {#if error}<p
        class="m-0 text-xs leading-relaxed whitespace-pre-line text-danger"
        role="alert"
      >
        {error}
      </p>
    {:else if conflict}<p class="m-0 text-xs text-warning" role="alert">
        This file has changed since you edited it.
      </p>{/if}
    <div class="flex flex-wrap items-center gap-2">
      <Button
        disabled={!dirty || saving}
        onclick={() => void toolsState.trackSave(save().then(Boolean))}
        >{conflict ? 'Save my version' : 'Save'}</Button
      >
      <Button variant="ghost" disabled={!dirty || saving} onclick={discard}
        >{conflict ? 'Use the new file' : 'Discard'}</Button
      >
      <Button
        variant="ghost"
        class="ml-auto"
        onclick={() =>
          void toolsApi
            .openDirectory(false)
            .catch((caught) => (error = normalizeError(caught).message))}
        >Open folder</Button
      >
    </div>
  </div>
</div>
