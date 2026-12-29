<script module lang="ts">
  export const installLabel = 'Installing MPV…';
</script>

<script lang="ts">
  import { open } from '@tauri-apps/plugin-dialog';
  import { linuxDesktop } from '../api';
  import Button from '../ui/Button.svelte';
  import SettingRow from '../ui/SettingRow.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import StatusChip from '../ui/StatusChip.svelte';
  import Switch from '../ui/Switch.svelte';
  import { cardBlockClass } from '../ui/styles';
  import {
    toolsApi,
    type SetupConfiguration,
    type ToolsSnapshot,
    type ToolView,
  } from '../providers/tools-api';
  import {
    activeToolPackage,
    availableToolUpdate,
    displayToolPath,
    packageVersion,
    previousVersion,
    toolOperationActive,
  } from '../providers/tools-presentation';
  import { toolsState } from '../providers/tools-state';
  import ChoiceTiles from './ChoiceTiles.svelte';
  import RowMenu, { type RowAction } from './RowMenu.svelte';
  import ToolProgress from './ToolProgress.svelte';

  type Mode = 'managed' | 'own';

  let { snapshot, mpv }: { snapshot: ToolsSnapshot; mpv: ToolView } = $props();

  let chosen = $state<Mode | null>(null);
  let configuration = $state<SetupConfiguration | null>(null);
  let folder = $state<string | null>(null);

  const pending = $derived($toolsState.pending.mpv);
  const installing = $derived(pending === installLabel);
  const checking = $derived($toolsState.checking.includes('mpv'));
  const working = $derived(
    toolOperationActive(snapshot.operation) &&
      snapshot.operation.tool === 'mpv',
  );
  const error = $derived($toolsState.errors.mpv);
  const active = $derived(activeToolPackage(mpv));
  const managed = $derived(
    mpv.preference.source === 'managed' && Boolean(active),
  );
  const mode = $derived.by((): Mode | null => {
    if (installing) return 'managed';
    if (chosen) return chosen;
    if (mpv.preference.source !== 'system')
      return mpv.preference.source === 'managed' ? 'managed' : 'own';
    if (!mpv.diagnostic) return null;
    return mpv.diagnostic.detected ? 'own' : 'managed';
  });

  const importFolder = $derived(folder ?? snapshot.ownConfiguration);
  const start = $derived(
    configuration ??
      (snapshot.savedConfiguration ? 'keep' : importFolder ? 'import' : 'new'),
  );
  const starts = $derived([
    ...(snapshot.savedConfiguration
      ? [
          {
            value: 'keep' as const,
            title: 'Keep the current one',
            description: 'Already in Thelxinoe',
          },
        ]
      : []),
    {
      value: 'import' as const,
      title: 'Import mine',
      description: importFolder
        ? displayToolPath(importFolder)
        : 'Choose a folder…',
      path: Boolean(importFolder),
    },
    {
      value: 'new' as const,
      title: 'Start new',
      description: 'With uosc and thumbfast',
    },
  ]);

  const update = $derived(availableToolUpdate(mpv));
  const previous = $derived(previousVersion(mpv));
  const ownVersion = $derived(
    mpv.diagnostic?.version?.match(/^mpv v?(\S+)/i)?.[1] ??
      mpv.diagnostic?.version?.split(/\r?\n/)[0],
  );
  const actions = $derived.by((): RowAction[] => {
    if (!active) return [];
    const { id } = active.package;
    return [
      ...(previous
        ? [
            {
              label: `${previous.older ? 'Go back to' : 'Use'} ${packageVersion(previous.item)}`,
              select: () => {
                const { item, older } = previous;
                void toolsState.run(
                  'mpv',
                  () =>
                    older
                      ? toolsApi.rollback('mpv')
                      : toolsApi.activate('mpv', item.id),
                  'Changing the version…',
                );
              },
            },
          ]
        : []),
      {
        label: 'Reinstall',
        disabled: mpv.inUse.includes(id),
        select: () =>
          void toolsState.run(
            'mpv',
            () => toolsApi.repair(id),
            'Reinstalling MPV…',
          ),
      },
    ].map((action) => ({
      ...action,
      disabled: Boolean(pending) || ('disabled' in action && action.disabled),
    }));
  });

  async function choose(next: Mode) {
    chosen = next;
    const source =
      next === 'managed'
        ? 'managed'
        : mpv.preference.customPath
          ? 'custom'
          : 'system';
    if (
      (mpv.preference.source === 'managed') !== (next === 'managed') &&
      (next === 'own' || (active && snapshot.savedConfiguration)) &&
      !(await toolsState.preference('mpv', { source }))
    )
      chosen = null;
  }

  async function chooseFolder() {
    const path = await open({
      directory: true,
      multiple: false,
      title: 'Choose an MPV configuration',
      defaultPath: importFolder ?? undefined,
    }).catch((caught: unknown) => toolsState.report('mpv', caught));
    if (typeof path !== 'string') return;
    folder = path;
    configuration = 'import';
  }

  async function install() {
    const installed = await toolsState.run(
      'mpv',
      () =>
        toolsApi.setup(
          start,
          start === 'import' ? (importFolder ?? undefined) : undefined,
        ),
      installLabel,
    );
    if (installed) chosen = configuration = folder = null;
  }

  async function chooseExecutable() {
    const path = await open({
      multiple: false,
      title: 'Choose MPV',
      filters: linuxDesktop
        ? undefined
        : [{ name: 'MPV', extensions: ['exe'] }],
    }).catch((caught: unknown) => toolsState.report('mpv', caught));
    if (typeof path === 'string')
      void toolsState.preference('mpv', { source: 'custom', customPath: path });
  }
</script>

{#snippet detail(text: string, tone?: 'danger' | 'path')}
  <p
    class={[
      'mt-0.75 mb-0 text-xs leading-relaxed wrap-anywhere whitespace-pre-line',
      tone === 'danger' ? 'text-danger' : 'text-muted',
      tone === 'path' && 'font-mono text-[11px]',
    ]}
    role={tone === 'danger' ? 'alert' : undefined}
  >
    {text}
  </p>
{/snippet}

<SettingsCard title="Player">
  <div class={cardBlockClass}>
    <ChoiceTiles
      label="MPV to use"
      choices={[
        {
          value: 'managed',
          title: 'Managed by Thelxinoe',
          description: 'Installed and updated for you',
        },
        {
          value: 'own',
          title: 'My own MPV',
          description: 'With its own configuration and plugins',
        },
      ]}
      value={mode}
      disabled={installing}
      onChange={(next) => void choose(next)}
    />
  </div>
  {#if mode === null}
    <SettingRow label="MPV" description="Looking for it…" />
  {:else if mode === 'own'}
    <SettingRow label={ownVersion ? `MPV ${ownVersion}` : 'MPV'}>
      {#snippet description()}
        {#if error}{@render detail(error, 'danger')}
        {:else if mpv.diagnostic?.warning}{@render detail(
            mpv.diagnostic.warning,
          )}
        {:else}{@render detail(
            displayToolPath(mpv.diagnostic?.path ?? mpv.selectedPath) ||
              (checking || !mpv.diagnostic
                ? 'Looking for it…'
                : 'Not installed on this computer'),
            mpv.diagnostic?.path || mpv.selectedPath ? 'path' : undefined,
          )}{/if}
      {/snippet}
      {#if checking || !mpv.diagnostic}<StatusChip>Checking</StatusChip>
      {:else if !mpv.diagnostic.detected}<StatusChip tone="warn"
          >Not found</StatusChip
        >
      {:else if mpv.diagnostic.warning}<StatusChip tone="warn"
          >Check setup</StatusChip
        >
      {:else}<StatusChip tone="ok">Ready</StatusChip>{/if}
      {#if mpv.preference.source === 'custom'}<Button
          variant="ghost"
          size="sm"
          onclick={() =>
            void toolsState.preference('mpv', {
              source: 'system',
              customPath: null,
            })}>Auto-detect</Button
        >{/if}
      <Button variant="secondary" size="sm" onclick={chooseExecutable}
        >Change…</Button
      >
    </SettingRow>
  {:else if installing || !managed}
    <div class={[cardBlockClass, 'grid gap-4']}>
      <div class="grid gap-2">
        <h3 class="m-0 text-xs font-semibold text-muted">Configuration</h3>
        <ChoiceTiles
          label="Configuration"
          choices={starts}
          value={start}
          disabled={installing}
          onChange={(next) => {
            if (next === 'import' && !importFolder) void chooseFolder();
            else configuration = next;
          }}
        />
      </div>
      {#if error}{@render detail(error, 'danger')}{/if}
      <div class="flex min-h-9 flex-wrap items-center gap-2">
        {#if installing}<ToolProgress operation={snapshot.operation} />
        {:else}
          <Button onclick={install} disabled={Boolean(pending)}
            >Install MPV</Button
          >
          {#if start === 'import'}<Button
              variant="ghost"
              onclick={() => void chooseFolder()}>Another folder…</Button
            >{/if}
        {/if}
      </div>
    </div>
  {:else if active}
    <SettingRow
      label={`MPV ${packageVersion(active.package)}`}
      class="min-h-16"
    >
      {#snippet description()}
        {#if error}{@render detail(error, 'danger')}
        {:else if update}{@render detail(
            `${packageVersion(update)} is available`,
          )}
        {:else if mpv.versions.length && !previous?.item.recommended}{@render detail(
            'Latest version',
          )}{/if}
      {/snippet}
      {#if working}
        <div class="flex w-64 max-w-full">
          <ToolProgress operation={snapshot.operation} />
        </div>
      {:else}
        {#if pending || checking}<StatusChip>{pending ?? 'Checking'}</StatusChip
          >
        {:else if mpv.diagnostic && !mpv.diagnostic.detected}<StatusChip
            tone="bad">Not working</StatusChip
          >
        {:else}<StatusChip tone="ok">Ready</StatusChip>{/if}
        {#if update}<Button
            size="sm"
            disabled={Boolean(pending)}
            onclick={() =>
              void toolsState.run(
                'mpv',
                () => toolsApi.install('mpv'),
                'Updating MPV…',
              )}>Update</Button
          >{/if}
        <RowMenu name="MPV" {actions} />
      {/if}
    </SettingRow>
    <SettingRow
      label="Automatic updates"
      description="MPV and its plugins"
      class="compact:grid-cols-[minmax(0,1fr)_auto]"
    >
      {#snippet children({ labelId })}<Switch
          labelledby={labelId}
          checked={mpv.preference.updatePolicy === 'automatic'}
          onCheckedChange={(on) =>
            void toolsState.preference('mpv', {
              updatePolicy: on ? 'automatic' : 'manual',
            })}
        />{/snippet}
    </SettingRow>
  {/if}
</SettingsCard>
