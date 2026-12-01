import { existsSync, statSync } from 'node:fs';
import { samplePath } from './playback.mjs';

// Device copies of the preview sample. Its file and subtitles are served beside
// the other preview media; the session endpoints only record what they hear.
export async function deviceCopiesApi(s, c) {
  const { path, method, body, json, fail } = c;
  if (path === '/device-copies' && method === 'POST') {
    if (!existsSync(samplePath))
      return fail(503, 'Install FFmpeg and restart dev:mock to save copies.');
    const item = s.library.find((item) => item.id === body.media_id);
    if (!item && !body.media_id.startsWith('youtube:'))
      return fail(404, 'Media not found');
    return json({
      state: 'ready',
      media_id: body.media_id,
      file_id: item?.fileId ?? `file-${body.media_id}`,
      generation: 'preview',
      edition: '',
      size: statSync(samplePath).size,
      duration: 90,
      video: true,
      chapters: [{ start: 0, title: 'Opening' }],
      subtitles: [
        { id: 'eng', language: 'eng', title: 'English', forced: false },
      ],
    });
  }
  if (path === '/device-copies/withdraw' && method === 'POST')
    return json({ withdrawn: true });
  if (path === '/device-copies/playback' && method === 'POST') {
    const playback = {
      id: `playback-${++s.sequence}`,
      media_id: body.media_id,
      position: body.position ?? 0,
      duration: body.duration,
    };
    s.playback[playback.id] = playback;
    return json({ id: playback.id, position: playback.position });
  }
  if (path === '/device-copies/played' && method === 'POST') {
    s.deviceCopiesPlayed.push(...body.items);
    return json({
      items: body.items.map((item) => ({ id: item.id, recorded: true })),
    });
  }
  return false;
}
