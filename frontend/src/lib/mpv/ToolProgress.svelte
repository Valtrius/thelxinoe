<script lang="ts">
  import ProgressBar from '../ui/ProgressBar.svelte';
  import { toolNames, type ToolOperation } from '../providers/tools-api';

  let { operation }: { operation: ToolOperation } = $props();
  const downloading = $derived(
    operation.phase === 'downloading' && operation.total > 0,
  );
  const megabytes = (bytes: number) => Math.round(bytes / 1_000_000);
</script>

<div class="flex h-8 min-w-0 flex-1 flex-col justify-center gap-2 text-xs">
  <div class="flex justify-between gap-4 text-muted">
    <span
      >{operation.phase === 'verifying' ? 'Checking' : 'Downloading'}
      {operation.tool ? toolNames[operation.tool] : 'MPV'}…</span
    >
    {#if downloading}<span class="tabular-nums"
        >{megabytes(operation.downloaded)} / {megabytes(operation.total)} MB</span
      >{/if}
  </div>
  <ProgressBar
    label="Installation"
    indeterminate={!downloading}
    value={downloading ? (operation.downloaded / operation.total) * 100 : null}
  />
</div>
