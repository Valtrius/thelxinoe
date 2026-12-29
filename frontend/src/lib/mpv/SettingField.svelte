<script lang="ts">
  import { RotateCcw } from '@lucide/svelte';
  import type { MpvOption } from '../providers/tools-api';
  import Button from '../ui/Button.svelte';
  import SettingRow from '../ui/SettingRow.svelte';
  import Switch from '../ui/Switch.svelte';
  import { formControlClass } from '../ui/styles';
  import type { MpvConfiguration } from './configuration.svelte';
  import {
    displayDefault,
    pickerColor,
    settingChanges,
    type MpvSetting,
  } from './settings';

  let {
    configuration,
    setting,
    option,
    group,
    editFile,
  }: {
    configuration: MpvConfiguration;
    /** Named where the setting stands outside its group. */
    group?: string;
    editFile: () => void;
  } & (
    | { setting: MpvSetting; option?: undefined }
    | { setting?: undefined; option: MpvOption }
  ) = $props();
  const id = $props.id();

  const name = $derived(setting?.name ?? option!.name);
  const label = $derived(setting?.label ?? option!.name);
  const written = $derived(configuration.value(name));
  const value = $derived(written ?? setting?.initial ?? '');
  const error = $derived(configuration.errors[name]);
  const editable = $derived(configuration.editable(name));
  const control = $derived(setting?.control);
  const color = $derived(
    control?.kind === 'color' ? pickerColor(value) : undefined,
  );
  const choices = $derived.by(() => {
    if (control?.kind === 'choice') return control.choices;
    if (setting) return [];
    const values =
      option!.type === 'Flag' ? ['yes', 'no'] : (option!.choices ?? []);
    return values.length
      ? [
          { value: '', label: `Default (${displayDefault(option!)})` },
          ...values.map((choice) => ({ value: choice, label: choice })),
        ]
      : [];
  });
  // The number shown while its slider moves.
  let sliding = $state<number | null>(null);

  function set(next: string | null) {
    if (next === '') next = null;
    if (next !== (written ?? null))
      configuration.set(name, settingChanges(name, next));
  }
</script>

<SettingRow
  {label}
  for={control?.kind === 'switch' ? undefined : id}
  class={[
    option && '[&_label]:font-mono',
    (control?.kind === 'switch' || control?.kind === 'color') &&
      'compact:grid-cols-[minmax(0,1fr)_auto]',
  ]
    .filter(Boolean)
    .join(' ')}
>
  {#snippet description()}
    {#if error}<p
        class="mt-0.75 mb-0 text-xs leading-relaxed whitespace-pre-line text-danger"
        role="alert"
      >
        {error}
      </p>
    {:else if group}<p class="mt-0.75 mb-0 text-xs text-muted">{group}</p>{/if}
  {/snippet}
  {#snippet children({ labelId })}
    {#if !editable}
      <Button variant="secondary" size="sm" onclick={editFile}
        >Edit in mpv.conf</Button
      >
    {:else}
      <!-- Keeps its place, so a change does not move the control. -->
      <Button
        variant="ghost"
        size="compact-icon"
        class={[
          written === undefined || written === setting?.initial
            ? 'invisible'
            : '',
          control?.kind !== 'switch' &&
            control?.kind !== 'color' &&
            'compact:order-last',
        ]
          .filter(Boolean)
          .join(' ')}
        title="Back to MPV's default"
        aria-label={`Back to MPV's default for ${label}`}
        onclick={() => set(null)}><RotateCcw size={14} /></Button
      >
      <div
        class={[
          'flex min-w-0 items-center justify-end gap-2.5',
          control?.kind !== 'switch' &&
            control?.kind !== 'color' &&
            'w-56 compact:w-auto compact:flex-1',
        ]}
      >
        {#if control?.kind === 'switch'}
          {@const { on, off } = control}
          <Switch
            labelledby={labelId}
            checked={value !== off}
            onCheckedChange={(checked) => set(checked ? on : off)}
          />
        {:else if control?.kind === 'range'}
          {@const { min, max, unit = '', inverted } = control}
          {@const shown = sliding ?? Number(value)}
          <input
            {id}
            type="range"
            class="min-w-0 flex-1 accent-accent"
            min={inverted ? 0 : min}
            max={inverted ? max - min : max}
            value={inverted ? max - shown : shown}
            oninput={(event) => {
              const position = event.currentTarget.valueAsNumber;
              sliding = inverted ? max - position : position;
            }}
            onchange={() => {
              if (sliding !== null) set(String(sliding));
              sliding = null;
            }}
          />
          <output
            for={id}
            class="w-10 shrink-0 text-right text-xs text-muted tabular-nums"
            >{inverted ? max - shown : shown}{unit}</output
          >
        {:else if color}
          <input
            {id}
            type="color"
            class="h-8.5 w-12 border border-line bg-surface-strong p-1"
            value={color.color}
            onchange={(event) =>
              set(`#${color.alpha}${event.currentTarget.value.slice(1)}`)}
          />
        {:else if choices.length}
          <select
            {id}
            class={formControlClass}
            value={setting ? value : (written ?? '')}
            onchange={(event) => set(event.currentTarget.value)}
          >
            {#each choices as choice (choice.value)}<option value={choice.value}
                >{choice.label}</option
              >{/each}
            {#if value && !choices.some((choice) => choice.value === value)}<option
                {value}>{value}</option
              >{/if}
          </select>
        {:else}
          <input
            {id}
            type="text"
            class={formControlClass}
            value={written ?? ''}
            placeholder={setting ? setting.initial : displayDefault(option!)}
            spellcheck="false"
            onchange={(event) => set(event.currentTarget.value.trim())}
          />
        {/if}
      </div>
    {/if}
  {/snippet}
</SettingRow>
