<script lang="ts">
  import type { Snippet } from 'svelte';

  let {
    tone,
    pulse = false,
    children,
  }: {
    tone: 'twitch' | 'kick' | 'neutral' | 'playing';
    pulse?: boolean;
    children: Snippet;
  } = $props();

  const tones = {
    twitch: 'border-[#9146ff]/80 text-[#bf94ff]',
    kick: 'border-[#53fc18]/55 text-[#72ff43]',
    neutral: 'border-white/20 text-white/75',
    playing: 'border-accent/55 text-accent',
  };
</script>

<span
  class={`border bg-[rgba(5,7,10,0.82)] px-[0.45rem] py-[0.28rem] card-text-[0.58rem] font-bold tracking-[0.1em] uppercase phone-card:px-1.5 phone-card:py-0.75 phone-card:text-[8.5px] ${tones[tone]} ${pulse ? 'animate-pulse' : ''}`}
>
  {@render children()}
</span>
