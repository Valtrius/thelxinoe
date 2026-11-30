<script lang="ts">
  import { Film } from '@lucide/svelte';
  import { readExtra } from './store';

  let { id, stored }: { id: string; stored: boolean } = $props();
  let url = $state<string>();
  $effect(() => {
    if (!stored) return;
    let created: string | undefined;
    let cancelled = false;
    void readExtra(id, 'artwork').then((file) => {
      if (cancelled || !file) return;
      created = URL.createObjectURL(file);
      url = created;
    });
    return () => {
      cancelled = true;
      if (created) URL.revokeObjectURL(created);
      url = undefined;
    };
  });
</script>

<div
  class="grid aspect-video w-28 shrink-0 place-items-center overflow-hidden border border-line bg-surface-soft text-muted compact:w-22"
>
  {#if url}<img src={url} alt="" class="size-full object-cover" />{:else}<Film
      class="size-5"
      aria-hidden="true"
    />{/if}
</div>
