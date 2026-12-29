import { normalizeError } from '../providers/api';
import { parseMpvConfig, setMpvOption } from '../providers/mpv-config';
import { loadMpvSchema } from '../providers/mpv-schema';
import { toolsApi, type MpvOption } from '../providers/tools-api';
import { toolsState } from '../providers/tools-state';
import { knownOptions } from './settings';

type Change = [name: string, value: string | null];

/** mpv.conf as the settings show it: each change is saved as soon as it is made. */
export class MpvConfiguration {
  #text = $state<string | null>(null);
  #changes = $state<Record<string, string | null>>({});
  options = $state<MpvOption[]>([]);
  optionsError = $state('');
  loadError = $state('');
  errors = $state<Record<string, string>>({});
  saved = $state(false);
  #saving = false;
  #savedTimer: ReturnType<typeof setTimeout> | undefined;
  #optionsKey = '';
  #queue: { source: string; changes: Change[] }[] = [];

  #known = $derived(this.options.length ? this.options : knownOptions);
  #parsed = $derived(parseMpvConfig(this.#text ?? '', this.#known));
  loaded = $derived(this.#text !== null);

  value(name: string): string | undefined {
    if (name in this.#changes) return this.#changes[name] ?? undefined;
    return this.#parsed.values.get(name)?.at(-1)?.value;
  }

  editable(name: string) {
    return !this.#parsed.complex && !this.#parsed.blocked.has(name);
  }

  async load() {
    try {
      this.#text = (await toolsApi.read('mpv.conf')).text;
      this.loadError = '';
    } catch (error) {
      this.loadError = normalizeError(error).message;
    }
  }

  async loadOptions(executable: string) {
    if (this.#optionsKey === executable) return;
    this.#optionsKey = executable;
    this.optionsError = '';
    try {
      const { options } = await loadMpvSchema(executable);
      if (this.#optionsKey === executable) this.options = options;
    } catch (error) {
      if (this.#optionsKey !== executable) return;
      this.#optionsKey = '';
      this.optionsError = normalizeError(error).message;
    }
  }

  /** `source` is the setting that shows an error of these changes. */
  set(source: string, changes: Change[]) {
    delete this.errors[source];
    for (const [name, value] of changes) this.#changes[name] = value;
    this.#queue.push({ source, changes });
    if (this.#saving) return;
    this.#saving = true;
    void toolsState.trackSave(this.#save());
  }

  async #save() {
    let success = true;
    this.saved = false;
    // One setting at a time, so MPV refusing one does not undo the others.
    while (this.#queue.length) {
      const { source, changes } = this.#queue.shift()!;
      if (this.#queue.some((later) => later.source === source)) continue;
      try {
        const document = await toolsApi.read('mpv.conf');
        let text = document.text;
        for (const [name, value] of changes)
          text = setMpvOption(text, name, value, this.#known);
        this.#text =
          text === document.text
            ? text
            : (await toolsApi.save('mpv.conf', text, document.revision)).text;
      } catch (error) {
        success = false;
        this.errors[source] = normalizeError(error).message;
      }
      const queued = this.#queue.flatMap((later) => later.changes);
      for (const [name] of changes)
        if (!queued.some(([later]) => later === name))
          delete this.#changes[name];
    }
    this.#saving = false;
    if (success) {
      this.saved = true;
      clearTimeout(this.#savedTimer);
      this.#savedTimer = setTimeout(() => (this.saved = false), 1800);
    }
    void toolsState.refresh().catch(() => {});
    return success;
  }
}
