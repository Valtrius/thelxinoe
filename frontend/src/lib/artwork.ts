export function libraryArtworkSet(value: string): string | undefined {
  if (!value) return undefined;
  try {
    const url = new URL(value, 'https://thelxinoe.invalid');
    const match =
      /^\/api\/v1\/catalog\/(?:[^/]+\/artwork|titles\/[^/]+\/\d+\/artwork\/(poster|fanart))$/.exec(
        url.pathname,
      );
    if (!match) return undefined;
    return (
      match[1] === 'fanart' ? [350, 500, 1000, 1920] : [250, 350, 500, 1000]
    )
      .map((width) => {
        url.searchParams.set('width', String(width));
        return `${value.startsWith('/') ? url.pathname + url.search : url.href} ${width}w`;
      })
      .join(', ');
  } catch {
    return undefined;
  }
}
