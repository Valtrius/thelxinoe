<script lang="ts">
  let { key, index }: { key: string; index: number } = $props();
</script>

<div
  class="border border-line bg-surface"
  data-layout-key={key}
  data-card-placeholder={index}
></div>
