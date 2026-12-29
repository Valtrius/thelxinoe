<script lang="ts">
  let { icon }: { icon: 'play' | 'pause' } = $props();
</script>

<svg
  class="size-full text-accent filter-[drop-shadow(0_0_1px_var(--background))_drop-shadow(0_0_3px_var(--background))_drop-shadow(0_2px_14px_color-mix(in_srgb,var(--background)_75%,transparent))]!"
  viewBox="0 0 24 24"
  fill="currentColor"
  aria-hidden="true"
>
  <path
    d={icon === 'play' ? 'M5.5 2l16 10-16 10z' : 'M5 3h5v18H5zM14 3h5v18h-5z'}
  />
</svg>
