import { describe, expect, it } from 'vitest';
import { pickerColor, searchSettings, settingChanges } from './settings';

describe('MPV settings', () => {
  it('finds a setting by its label or its MPV name, and any other option by name', () => {
    const options = [
      { name: 'sub-color', type: 'Color' },
      { name: 'sub-shadow-color', type: 'Color' },
      { name: 'v', type: 'Flag' },
      { name: 'ytdl-raw-options', type: 'Key/value list' },
    ];
    const names = (query: string) => {
      const found = searchSettings(query, options);
      return [
        found.settings.map((setting) => setting.name),
        found.options.map((option) => option.name),
      ];
    };
    expect(names('color')).toEqual([
      ['deband', 'sub-color'],
      ['sub-shadow-color'],
    ]);
    expect(names('subtitles size')).toEqual([['sub-font-size'], []]);
    expect(names('v')[1]).toEqual([]);
    expect(names('ytdl')).toEqual([[], []]);
  });

  it('follows the display while motion is smoothed', () => {
    expect(settingChanges('interpolation', 'yes')).toEqual([
      ['interpolation', 'yes'],
      ['video-sync', 'display-resample'],
    ]);
    expect(settingChanges('interpolation', 'no')).toContainEqual([
      'video-sync',
      null,
    ]);
  });

  it('keeps the transparency a color picker cannot show', () => {
    expect(pickerColor('#80FCCE00')).toEqual({ alpha: '80', color: '#FCCE00' });
    expect(pickerColor('#FCCE00')).toEqual({ alpha: '', color: '#FCCE00' });
    expect(pickerColor('1.0/0.5/0.2')).toBeNull();
  });
});
