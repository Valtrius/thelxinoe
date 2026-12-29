<script lang="ts" generics="Value extends string">
  import { formControlClass } from '../ui/styles';

  let {
    label,
    choices,
    value,
    disabled = false,
    onChange,
  }: {
    label: string;
    choices: {
      value: Value;
      title: string;
      description: string;
      path?: boolean;
    }[];
    value: Value | null;
    disabled?: boolean;
    onChange: (value: Value) => void;
  } = $props();
  const id = $props.id();
  let group: HTMLDivElement;

  function choose(next: Value) {
    onChange(next);
    // The choice can be refused, or wait for a folder.
    for (const input of group.querySelectorAll('input'))
      input.checked = input.value === value;
  }
</script>

<div
  bind:this={group}
  role="radiogroup"
  aria-label={label}
  class="grid grid-cols-[repeat(auto-fit,minmax(min(210px,100%),1fr))] gap-3"
>
  {#each choices as choice (choice.value)}
    <label
      class={[
        'flex min-w-0 items-start gap-2.5 border border-line bg-surface-soft px-3.5 py-3 transition-colors has-checked:border-line-strong has-checked:bg-accent-soft',
        disabled ? 'opacity-55' : 'cursor-pointer hover:border-line-strong',
      ]}
    >
      <input
        type="radio"
        name={id}
        value={choice.value}
        class={[formControlClass, 'mt-0.5 disabled:opacity-100']}
        checked={value === choice.value}
        {disabled}
        onchange={() => choose(choice.value)}
      />
      <span class="min-w-0">
        <span class="block text-[13px] leading-snug font-[550]"
          >{choice.title}</span
        >
        <span
          class={[
            'mt-0.75 block text-xs leading-relaxed wrap-anywhere text-muted',
            choice.path && 'font-mono text-[11px]',
          ]}>{choice.description}</span
        >
      </span>
    </label>
  {/each}
</div>
