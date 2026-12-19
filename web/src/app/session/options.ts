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

/** The short model name for the title bar, like `Opus 5.5`; '' without a model. */
export function modelName(options: acp.SessionConfigOption[]) {
  const o = options.find((o) => o.type === 'select' && o.category === 'model');
  // Short enough to share the line under the title with the project.
  return o ? splitModel(currentName(o as SelectOption)).name.replace(/^Claude /, '') : '';
}
