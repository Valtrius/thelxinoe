<script lang="ts">
  import { linear } from 'svelte/easing';
  import { scale, type TransitionConfig } from 'svelte/transition';
  import CenterPlaybackIcon from './CenterPlaybackIcon.svelte';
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
      class="paused-indicator relative size-19"
      data-sidebar-resize="xy-pos"
      in:scale={{ start: 0.6, duration: getAnimationDuration() }}
      out:scale={{
        start: 1.6,
        duration: 2 * getAnimationDuration(),
        easing: linear,
      }}
    >
      <span class="absolute inset-0 opacity-0" in:giveWay
        ><CenterPlaybackIcon icon="pause" /></span
      >
      <span
        class="absolute inset-0"
        in:scale={{
          start: 0.5,
          delay: getAnimationDuration(),
          duration: getAnimationDuration(),
        }}><CenterPlaybackIcon icon="play" /></span
      >
    </div>
  {/if}
</div>
