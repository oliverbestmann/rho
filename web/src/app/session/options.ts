import type * as acp from '@agentclientprotocol/sdk';

export type SelectOption = acp.SessionConfigOption & { type: 'select' };

/** An option's choices, groups flattened. */
export function choices(option: SelectOption): acp.SessionConfigSelectOption[] {
  return (
    option.options as (acp.SessionConfigSelectOption | acp.SessionConfigSelectGroup)[]
  ).flatMap((o) => ('group' in o ? o.options : [o]));
}

/** The name of an option's current value, or the value itself if it is not a choice. */
export function currentName(option: SelectOption) {
  return choices(option).find((o) => o.value === option.currentValue)?.name ?? option.currentValue;
}

/** A model's name and provider from rho's `Claude Opus 5.5 (anthropic)`. */
export function splitModel(name: string) {
  const m = /^(.*) \(([^()]*)\)$/.exec(name);
  return m ? { name: m[1], provider: m[2] } : { name, provider: '' };
}

/** Model, thinking and profile, like `Opus 5.5 · high · write`; '' without a model. */
export function optionSummary(options: acp.SessionConfigOption[]) {
  const name = (category: string) => {
    const o = options.find((o) => o.type === 'select' && o.category === category);
    return o ? currentName(o as SelectOption) : '';
  };
  // Short enough to fit under the title on a phone.
  const model = splitModel(name('model')).name.replace(/^Claude /, '');
  if (!model) return '';
  return [model, name('thought_level'), name('mode').toLowerCase()].filter(Boolean).join(' · ');
}
