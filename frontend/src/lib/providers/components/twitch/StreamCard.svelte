<script lang="ts">
  import { desktop } from '../../../api';
  import { Copy, ExternalLink, MessageSquareText, Radio } from '@lucide/svelte';
  import type { TwitchLiveStream } from '../../types';
  import { twitchPreview, twitchPreviewSet } from '../../utils';
  import LiveCard from '../ui/LiveCard.svelte';
  import LiveCardBadge from '../ui/LiveCardBadge.svelte';
  import CardShortcutButton from '../ui/CardShortcutButton.svelte';

  let {
    stream,
    thumbnailSizes,
    playbackReady,
    isPlaying,
    isLaunching,
    onWatch,
    onCopy,
    onOpen,
    onChat,
  }: {
    stream: TwitchLiveStream;
    /** The card's rendered width, for picking the preview's size. */
    thumbnailSizes: string;
    playbackReady: boolean;
    isPlaying: boolean;
    isLaunching: boolean;
    onWatch: (stream: TwitchLiveStream) => void;
    onCopy: (stream: TwitchLiveStream) => void;
    onOpen: (stream: TwitchLiveStream) => void;
    onChat: (stream: TwitchLiveStream) => void;
  } = $props();

  const thumbnail = $derived(
    stream.thumbnailUrl ? twitchPreview(stream.thumbnailUrl, 640) : undefined,
  );
  const thumbnailSrcset = $derived(
    stream.thumbnailUrl ? twitchPreviewSet(stream.thumbnailUrl) : undefined,
  );
</script>

<LiveCard
  provider="twitch"
  streamId={stream.streamId}
  displayName={stream.displayName}
  title={stream.title}
  thumbnailUrl={thumbnail}
  {thumbnailSrcset}
  {thumbnailSizes}
  profileImageUrl={stream.profileImageUrl}
  statistics={stream}
  {isPlaying}
  {isLaunching}
  watchDisabled={!playbackReady || isPlaying || isLaunching}
  watchLabel={isLaunching
    ? `${stream.displayName} is launching`
    : isPlaying
      ? `${stream.displayName} is already playing`
      : `Watch ${stream.displayName}${desktop ? ' in MPV' : ''}`}
  onWatch={() => onWatch(stream)}
>
  {#snippet badges()}
    <LiveCardBadge tone="twitch">Live</LiveCardBadge>
  {/snippet}
  {#snippet fallback()}
    <span
      class="absolute inset-0 bg-[repeating-linear-gradient(135deg,transparent_0_18px,rgba(145,70,255,0.12)_18px_19px)]"
    ></span>
    <Radio class="absolute bottom-5 left-5 size-10 text-white/15" />
  {/snippet}
  {#snippet shortcuts()}
    <CardShortcutButton
      provider="twitch"
      aria-label={`Copy ${stream.displayName} URL`}
      title="Copy Twitch URL"
      onclick={() => onCopy(stream)}
    >
      <Copy class="size-3.5" />
    </CardShortcutButton>
    <CardShortcutButton
      provider="twitch"
      aria-label={`Open ${stream.displayName} in browser`}
      title="Open in browser"
      onclick={() => onOpen(stream)}
    >
      <ExternalLink class="size-3.5" />
    </CardShortcutButton>
    <CardShortcutButton
      provider="twitch"
      aria-label={`Open ${stream.displayName} chat in browser`}
      title="Open chat in browser"
      onclick={() => onChat(stream)}
    >
      <MessageSquareText class="size-3.5" />
    </CardShortcutButton>
  {/snippet}
  {#snippet metadata()}
    <div
      class="mt-3 card-text-[0.62rem] tracking-[0.06em] text-muted uppercase phone-card:card-pixels phone-card:mt-1.5 phone-card:text-[9px]"
    >
      <span>{stream.gameName ?? 'Uncategorised'}</span>
    </div>
  {/snippet}
</LiveCard>
