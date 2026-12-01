import type { Chapter } from '../chapters';

/** Where a device copy is: its file arrives in chunks once the server describes it. */
export type CopyState =
  'queued' | 'waiting' | 'downloading' | 'complete' | 'failed';
export type CopySubtitle = {
  id: string;
  language: string;
  title: string;
  forced: boolean;
};
/** What a device copy stores beside its file. */
export type DeviceCopy = {
  media_id: string;
  kind: 'movie' | 'episode' | 'youtube';
  title: string;
  /** The show and episode, or the channel. */
  detail?: string;
  saved_at: number;
  state: CopyState;
  error?: string;
  /** The server filed a YouTube download request for this copy. */
  requested?: boolean;
  file_id?: string;
  generation?: string;
  edition?: string;
  /** The file the server converted for this copy. */
  prepared?: string;
  size?: number;
  received: number;
  /** Doesn't transfer until resumed. */
  paused?: boolean;
  duration?: number;
  video?: boolean;
  chapters?: Chapter[];
  subtitles?: CopySubtitle[];
  /** The subtitle shown when subtitles are off. */
  forced_subtitle?: string;
  artwork?: boolean;
};
/** Who the copies of this browser belong to. */
export type Owner = { server: string; user: string };

export function deviceStorageSupported() {
  return (
    typeof navigator !== 'undefined' &&
    typeof navigator.storage?.getDirectory === 'function' &&
    typeof FileSystemFileHandle !== 'undefined' &&
    'createWritable' in FileSystemFileHandle.prototype &&
    // Its media files are written by a worker's synchronous access handle,
    // which only workers see.
    typeof Worker !== 'undefined'
  );
}

async function root() {
  const storage = await navigator.storage.getDirectory();
  return storage.getDirectoryHandle('device-copies', { create: true });
}
const folderName = (id: string) => encodeURIComponent(id);
async function folder(id: string, create = false) {
  return (await root()).getDirectoryHandle(folderName(id), { create });
}
async function readJson<T>(
  directory: FileSystemDirectoryHandle,
  name: string,
): Promise<T | undefined> {
  try {
    const file = await (await directory.getFileHandle(name)).getFile();
    return JSON.parse(await file.text()) as T;
  } catch {
    return undefined;
  }
}
async function writeFile(
  directory: FileSystemDirectoryHandle,
  name: string,
  data: Blob | string,
) {
  const writable = await (
    await directory.getFileHandle(name, { create: true })
  ).createWritable();
  await writable.write(data);
  await writable.close();
}

/** The copies stored here; `clean` also deletes what a transfer wrote after its copy was deleted. */
export async function listCopies(clean = true): Promise<DeviceCopy[]> {
  const copies: DeviceCopy[] = [];
  for await (const handle of (await root()).values()) {
    if (handle.kind !== 'directory') continue;
    const copy = await readJson<DeviceCopy>(
      handle as FileSystemDirectoryHandle,
      'copy.json',
    );
    if (copy) copies.push(copy);
    else if (clean) await removeCopy(decodeURIComponent(handle.name));
  }
  return copies.sort((a, b) => b.saved_at - a.saved_at);
}
export async function readCopy(id: string) {
  try {
    return await readJson<DeviceCopy>(await folder(id), 'copy.json');
  } catch {
    return undefined;
  }
}
export async function saveCopy(copy: DeviceCopy) {
  await writeFile(
    await folder(copy.media_id, true),
    'copy.json',
    JSON.stringify(copy),
  );
}
export async function removeCopy(id: string) {
  await (
    await root()
  )
    .removeEntry(folderName(id), { recursive: true })
    .catch(() => {});
}
/**
 * Deletes every copy, then whom they belonged to: copies that can't be deleted keep
 * their owner, so the next account to sign in deletes them before it sees any.
 */
export async function clearCopies() {
  const copies = await root();
  for (let attempt = 1; ; attempt++) {
    try {
      const names: string[] = [];
      for await (const handle of copies.values())
        if (handle.kind === 'directory') names.push(handle.name);
      for (const name of names)
        await copies.removeEntry(name, { recursive: true });
      break;
    } catch (error) {
      if (attempt === 5) throw error;
      // A closed transfer's worker lets go of its file shortly after.
      await new Promise((resolve) => setTimeout(resolve, 500));
    }
  }
  const storage = await navigator.storage.getDirectory();
  await storage.removeEntry('device-copies', { recursive: true });
}

/** The copy's media file, as far as it arrived. */
export async function copyFile(id: string): Promise<File> {
  return (await mediaHandle(id)).getFile();
}
/** The handle of the copy's media file, which the transfer worker writes. */
export async function mediaHandle(id: string) {
  return (await folder(id, true)).getFileHandle('media', { create: true });
}
export async function writeExtra(
  id: string,
  name: string,
  data: Blob | string,
) {
  await writeFile(await folder(id, true), name, data);
}
export async function readExtra(
  id: string,
  name: string,
): Promise<File | undefined> {
  try {
    return await (await (await folder(id)).getFileHandle(name)).getFile();
  } catch {
    return undefined;
  }
}

export async function readOwner() {
  return readJson<Owner>(await root(), 'owner.json');
}
export async function writeOwner(owner: Owner) {
  await writeFile(await root(), 'owner.json', JSON.stringify(owner));
}
