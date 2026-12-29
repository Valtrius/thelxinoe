<script lang="ts">
  import { linear } from 'svelte/easing';
  import { scale, type TransitionConfig } from 'svelte/transition';
  import { getAnimationDuration } from './motion';

  let { paused }: { paused: boolean } = $props();

  /** Shows what just happened before the icon turns into what comes next. */
  const giveWay: (node: Element) => TransitionConfig = () => {
    const duration = getAnimationDuration();
    return {
      delay: duration,
      duration,
      css: (t, u) => `opacity: ${u}; transform: scale(${1 - t / 2});`,
    };
  };
</script>

<!-- Clicks fall through to the picture, which already plays and pauses. -->
<div
  class="pointer-events-none absolute inset-0 flex items-center justify-center"
  data-sidebar-resize="xy"
  data-sidebar-resize-origin
  aria-hidden="true"
>
  {#if paused}
    <div
      class="paused-indicator relative size-19 text-accent filter-[drop-shadow(0_0_1px_var(--background))_drop-shadow(0_0_3px_var(--background))_drop-shadow(0_2px_14px_color-mix(in_srgb,var(--background)_75%,transparent))]"
      data-sidebar-resize="xy-pos"
      in:scale={{ start: 0.6, duration: getAnimationDuration() }}
      out:scale={{
        start: 1.6,
        duration: 2 * getAnimationDuration(),
        easing: linear,
      }}
    >
      <svg
        class="absolute inset-0 opacity-0"
        viewBox="0 0 24 24"
        fill="currentColor"
        in:giveWay><path d="M5 3h5v18H5zM14 3h5v18h-5z" /></svg
      >
      <svg
        class="absolute inset-0"
        viewBox="0 0 24 24"
        fill="currentColor"
        in:scale={{
          start: 0.5,
          delay: getAnimationDuration(),
          duration: getAnimationDuration(),
        }}><path d="M5.5 2l16 10-16 10z" /></svg
      >
    </div>
  {/if}
</div>
