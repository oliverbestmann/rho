import type * as acp from '@agentclientprotocol/sdk';
import { currentName, modelName } from './options';

type Select = acp.SessionConfigOption & { type: 'select' };
const select = (category: string, currentValue: string, names: Record<string, string>) =>
  ({
    id: category,
    name: category,
    type: 'select',
    category,
    currentValue,
    options: Object.entries(names).map(([value, name]) => ({ value, name })),
  }) as Select;

describe('modelName', () => {
  it('shortens the current model', () => {
    const model = select('model', 'o', { o: 'Claude Opus 5.5 (anthropic)', g: 'GPT' });
    const thinking = select('thought_level', 'h', { h: 'high' });
    expect(modelName([thinking, model])).toBe('Opus 5.5');
    expect(modelName([select('model', 'g', { g: 'GPT' })])).toBe('GPT');
    expect(modelName([thinking])).toBe('');
  });
});

describe('currentName', () => {
  it('names the current value, also in groups', () => {
    const option = {
      ...select('model', 'b', {}),
      options: [
        { group: 'g', name: 'Group', options: [{ value: 'a', name: 'Alpha' }] },
        { group: 'h', name: '', options: [{ value: 'b', name: 'Beta' }] },
      ],
    } as Select;
    expect(currentName(option)).toBe('Beta');
    expect(currentName(select('mode', 'x', { w: 'Write' }))).toBe('x');
  });
});
