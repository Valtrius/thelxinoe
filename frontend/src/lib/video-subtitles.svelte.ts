import { api } from './api';
import type { Playback, Preferences } from './playback';

/** The subtitles of a video: which one shows, when, and how large. */
export class VideoSubtitles {
  /** The id of the subtitle that shows, or 'off'. */
  selected = $state('off');
  /** Seconds the subtitles show later, for this playback only. */
  offset = $state(0);
  size = $state(1);
  /** Styled tracks whose renderer failed, shown as WebVTT instead. */
  private unstyled = $state.raw<string[]>([]);
  readonly shown = $derived.by(() => this.track(this.selected));
  /** The one that shows, when its own renderer draws it. */
  readonly styled = $derived(
    this.shown?.url &&
      ['ass', 'ssa'].includes(this.shown.codec ?? '') &&
      !this.unstyled.includes(this.shown.id)
      ? this.shown
      : undefined,
  );
  private last: string | null = null;
  /** Until the user picks one, the server chooses the subtitle for the audio that plays. */
  private chosen = false;
  private readonly cueTimes = new WeakMap<
    TextTrackCue,
    { start: number; end: number }
  >();
  private sizeSave: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly playback: () => Playback | null) {}

  private track(id: string) {
    return this.playback()?.subtitles.find((track) => track.id === id);
  }
  /** What the user asks of the server, or null to leave it the choice. */
  get request() {
    return this.chosen ? this.selected || null : null;
  }
  /** Another video starts from the user's preferences. */
  reset(size = 1) {
    this.selected = '';
    this.chosen = false;
    this.offset = 0;
    this.size = size;
    this.unstyled = [];
  }
  /** Shows what the server selected. */
  follow(selected: string | null) {
    this.selected = selected ?? 'off';
    if (selected && selected !== 'off') this.last = selected;
  }
  /** Whether going to `id` starts the transcode again, which burns a picture subtitle in. */
  restarts(id: string) {
    return [id, this.selected].some((id) => {
      const track = this.track(id);
      return !!track && !track.url;
    });
  }
  choose(id: string) {
    this.chosen = true;
    if (id !== 'off') this.last = id;
    else if (this.selected && this.selected !== 'off')
      this.last = this.selected;
    this.selected = id;
  }
  /** What the subtitle key goes to, if the video has any subtitles. */
  get toggled() {
    const playback = this.playback();
    const tracks = playback?.subtitles ?? [];
    if (!tracks.length) return undefined;
    if (this.selected !== 'off') return 'off';
    return (
      [this.last, playback?.selected_subtitle].find(
        (id) => !!id && id !== 'off' && !!this.track(id),
      ) ??
      // A picture subtitle would start a transcode; a text one shows at once.
      (tracks.find((track) => track.url) ?? tracks[0]).id
    );
  }
  shift(seconds: number) {
    if (!this.shown?.url) return false;
    this.offset = Math.round((this.offset + seconds) * 10) / 10;
    return true;
  }
  resize(step: number) {
    const size = Math.max(0.5, Math.min(2, this.size + step));
    this.size = Math.round(size * 10) / 10;
    clearTimeout(this.sizeSave);
    this.sizeSave = setTimeout(async () => {
      try {
        const saved = await api<Preferences>('/playback/preferences');
        await api('/playback/preferences', 'PUT', {
          ...saved,
          subtitle_size: this.size,
        });
      } catch {
        // The size still applies to this playback.
      }
    }, 500);
  }
  /** The styled renderer cannot draw the track `id`. */
  unstyle(id: string) {
    this.unstyled = [...this.unstyled, id];
  }
  /** Applies the selection and the offset to the tracks of `element`. */
  show(element: HTMLMediaElement) {
    const shift = this.offset - (this.playback()?.timeline_start ?? 0);
    for (const track of element.textTracks) {
      track.mode =
        track.id === this.selected && !this.styled ? 'showing' : 'disabled';
      for (const cue of track.cues ?? []) {
        let original = this.cueTimes.get(cue);
        if (!original) {
          original = { start: cue.startTime, end: cue.endTime };
          this.cueTimes.set(cue, original);
        }
        cue.startTime = Math.max(0, original.start + shift);
        cue.endTime = Math.max(0, original.end + shift);
      }
    }
  }
}
