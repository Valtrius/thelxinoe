import type { MpvOption } from '../providers/tools-api';

type Control =
  | { kind: 'switch'; on: string; off: string }
  | { kind: 'choice'; choices: { value: string; label: string }[] }
  | {
      kind: 'range';
      min: number;
      max: number;
      unit?: string;
      /** Shown as the distance from the maximum, which MPV stores. */
      inverted?: boolean;
    }
  | { kind: 'color' }
  | { kind: 'text' };

export interface MpvSetting {
  name: string;
  label: string;
  control: Control;
  /** MPV's default. */
  initial: string;
}

const yesNo: Control = { kind: 'switch', on: 'yes', off: 'no' };

export const mpvSettings: { title: string; settings: MpvSetting[] }[] = [
  {
    title: 'Picture',
    settings: [
      {
        name: 'profile',
        label: 'Quality',
        control: {
          kind: 'choice',
          choices: [
            { value: 'fast', label: 'Fast' },
            { value: 'default', label: 'Balanced' },
            { value: 'high-quality', label: 'High' },
          ],
        },
        initial: 'default',
      },
      {
        name: 'hwdec',
        label: 'Hardware decoding',
        control: { kind: 'switch', on: 'auto', off: 'no' },
        initial: 'no',
      },
      {
        name: 'deband',
        label: 'Reduce color banding',
        control: yesNo,
        initial: 'no',
      },
      {
        name: 'interpolation',
        label: 'Smooth motion',
        control: yesNo,
        initial: 'no',
      },
    ],
  },
  {
    title: 'Sound',
    settings: [
      {
        name: 'volume',
        label: 'Starting volume',
        control: { kind: 'range', min: 0, max: 130, unit: '%' },
        initial: '100',
      },
    ],
  },
  {
    title: 'Subtitles',
    settings: [
      {
        name: 'sub-font',
        label: 'Font',
        control: { kind: 'text' },
        initial: 'sans-serif',
      },
      {
        name: 'sub-font-size',
        label: 'Size',
        control: { kind: 'range', min: 16, max: 80 },
        initial: '38',
      },
      {
        name: 'sub-color',
        label: 'Color',
        control: { kind: 'color' },
        initial: '#FFFFFF',
      },
      { name: 'sub-bold', label: 'Bold', control: yesNo, initial: 'no' },
      {
        name: 'sub-pos',
        label: 'Distance from the bottom',
        control: {
          kind: 'range',
          min: 50,
          max: 100,
          unit: '%',
          inverted: true,
        },
        initial: '100',
      },
    ],
  },
  {
    title: 'Window',
    settings: [
      {
        name: 'fullscreen',
        label: 'Start in full screen',
        control: yesNo,
        initial: 'no',
      },
      {
        name: 'border',
        label: 'Window border',
        control: yesNo,
        initial: 'yes',
      },
    ],
  },
];

const allSettings = mpvSettings.flatMap((group) => group.settings);

/** What the form must know to read these options before MPV lists its own. */
export const knownOptions: MpvOption[] = allSettings.map((setting) => ({
  name: setting.name,
  type:
    setting.control.kind === 'switch' && setting.control.on === 'yes'
      ? 'Flag'
      : 'String',
}));

/** The options a change to one setting writes; null returns to MPV's default. */
export function settingChanges(
  name: string,
  value: string | null,
): [string, string | null][] {
  // MPV only interpolates while it follows the display's clock.
  return name === 'interpolation'
    ? [
        [name, value],
        ['video-sync', value === 'yes' ? 'display-resample' : null],
      ]
    : [[name, value]];
}

const unsupported = new Set([
  'Print',
  'Key/value list',
  'Object settings list',
]);
const actions = new Set([
  'help',
  'include',
  'show-profile',
  'list-options',
  'list-properties',
]);

export function searchSettings(query: string, options: MpvOption[]) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (text: string) => words.every((word) => text.includes(word));
  const settings = mpvSettings.flatMap((group) =>
    group.settings
      .filter((setting) =>
        matches(
          `${setting.name} ${group.title} ${setting.label}`.toLowerCase(),
        ),
      )
      .map((setting) => ({ ...setting, group: group.title })),
  );
  return {
    settings,
    options: options.filter(
      (option) =>
        option.name.length > 1 &&
        !unsupported.has(option.type) &&
        !actions.has(option.name) &&
        !allSettings.some((setting) => setting.name === option.name) &&
        matches(option.name),
    ),
  };
}

export function displayDefault(option: MpvOption) {
  const value = option['default-value'];
  if (value === undefined || value === '') return 'Not set';
  if (typeof value === 'boolean') return value ? 'yes' : 'no';
  if (Array.isArray(value)) return value.join(',') || 'Not set';
  return typeof value === 'object' ? 'Not set' : String(value);
}

/** The picker's color, and what MPV writes before it: its transparency. */
export function pickerColor(value: string) {
  const match = value.match(/^#([\da-f]{2})?([\da-f]{6})$/i);
  return match && { alpha: match[1] ?? '', color: `#${match[2]}` };
}
