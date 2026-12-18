import type * as acp from '@agentclientprotocol/sdk';
import { currentName, optionSummary } from './option-select';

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

describe('optionSummary', () => {
  it('puts the thinking level into the model name', () => {
    const model = select('model', 'o', { o: 'Claude Opus 5.5 (anthropic)', g: 'GPT' });
    const thinking = select('thought_level', 'h', { h: 'high' });
    const profile = select('mode', 'w', { w: 'Write' });
    expect(optionSummary([profile, model, thinking])).toBe('Opus 5.5 (anthropic, high)');
    expect(optionSummary([select('model', 'g', { g: 'GPT' }), thinking])).toBe('GPT (high)');
    expect(optionSummary([model])).toBe('Opus 5.5 (anthropic)');
    expect(optionSummary([profile])).toBe('');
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
