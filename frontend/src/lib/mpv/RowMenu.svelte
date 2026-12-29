<script module lang="ts">
  export interface RowAction {
    label: string;
    select: () => void;
    disabled?: boolean;
    danger?: boolean;
  }
</script>

<script lang="ts">
  import { DropdownMenu } from 'bits-ui';
  import { Ellipsis } from '@lucide/svelte';
  import Button from '../ui/Button.svelte';
  import MenuBackdrop, { ignoreBackdrop } from '../ui/MenuBackdrop.svelte';

  let { name, actions }: { name: string; actions: RowAction[] } = $props();
  let open = $state(false);
</script>

{#if actions.length}
  <DropdownMenu.Root bind:open>
    <DropdownMenu.Trigger>
      {#snippet child({ props })}<Button
          {...props}
          variant="ghost"
          size="compact-icon"
          aria-label={`More actions for ${name}`}
          title="More actions"><Ellipsis size={16} /></Button
        >{/snippet}
    </DropdownMenu.Trigger>
    <DropdownMenu.Portal>
      {#if open}<MenuBackdrop close={() => (open = false)} />{/if}
      <DropdownMenu.Content
        align="end"
        sideOffset={4}
        preventScroll={false}
        onInteractOutside={ignoreBackdrop}
        class="z-50 grid min-w-48 border border-line-strong bg-surface-strong p-1.5 shadow-2xl"
      >
        {#each actions as action (action.label)}
          <DropdownMenu.Item
            disabled={action.disabled}
            onSelect={action.select}
            class={[
              'flex h-8 w-full cursor-default items-center px-2.5 text-left text-xs whitespace-nowrap outline-none data-[disabled]:opacity-45 data-[highlighted]:bg-accent-soft compact:h-11 compact:text-[13px]',
              action.danger
                ? 'text-danger'
                : 'text-muted data-[highlighted]:text-foreground',
            ]}>{action.label}</DropdownMenu.Item
          >
        {/each}
      </DropdownMenu.Content>
    </DropdownMenu.Portal>
  </DropdownMenu.Root>
{/if}
