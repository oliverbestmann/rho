import type * as acp from '@agentclientprotocol/sdk';

export type Value = string | string[] | boolean;

/** One form field from an elicitation schema property. */
export interface Field {
  key: string;
  title: string;
  description?: string;
  required: boolean;
  type: 'text' | 'number' | 'choice' | 'multi' | 'boolean';
  options: { value: string; title: string; description?: string }[];
}

/** A choice field, with the text field rho pairs with it for an own answer. */
export interface Question {
  field: Field;
  /** rho's short header: the first paragraph of the choice's description. */
  label: string;
  /** The rest of the description. */
  more: string;
  text?: Field;
}

/** The fields of a form request; none for a request without a schema. */
export function formFields(request: acp.CreateElicitationRequest): Field[] {
  if (request.mode !== 'form') return [];
  const schema = (request as acp.ElicitationFormMode).requestedSchema;
  const required = new Set(schema.required ?? []);
  return Object.entries(schema.properties ?? {}).map(([key, p]) =>
    toField(key, p, required.has(key)),
  );
}

/** The choice fields as questions, with their text fields (`q0` and `q0_text`), and the other fields. */
export function splitQuestions(fields: Field[]): { questions: Question[]; others: Field[] } {
  const byKey = new Map(fields.map((f) => [f.key, f]));
  const questions = fields
    .filter((f) => f.type === 'choice' || f.type === 'multi')
    .map((field) => {
      const [label, ...more] = (field.description ?? '').split('\n\n');
      const text = byKey.get(`${field.key}_text`);
      return {
        field,
        label,
        more: more.join('\n\n'),
        text: text?.type === 'text' ? text : undefined,
      };
    });
  const used = new Set(questions.flatMap((q) => [q.field, q.text]));
  return { questions, others: fields.filter((f) => !used.has(f)) };
}

function toField(key: string, p: acp.ElicitationPropertySchema, required: boolean): Field {
  const s = p as Record<string, unknown>;
  const field: Field = {
    key,
    title: (s['title'] as string) ?? key,
    description: (s['description'] as string) ?? undefined,
    required,
    type: 'text',
    options: [],
  };
  const titled = (list: unknown) =>
    ((list as acp.EnumOption[] | undefined) ?? []).map((o) => ({
      value: o.const,
      title: o.title,
      description: o.description ?? undefined,
    }));
  const plain = (list: unknown) =>
    ((list as string[] | undefined) ?? []).map((v) => ({ value: v, title: v }));
  switch (p.type) {
    case 'boolean':
      return { ...field, type: 'boolean' };
    case 'number':
    case 'integer':
      return { ...field, type: 'number' };
    case 'array': {
      const items = (s['items'] ?? {}) as Record<string, unknown>;
      return {
        ...field,
        type: 'multi',
        options: items['anyOf'] ? titled(items['anyOf']) : plain(items['enum']),
      };
    }
    case 'string':
      if (s['oneOf']) return { ...field, type: 'choice', options: titled(s['oneOf']) };
      if (s['enum']) return { ...field, type: 'choice', options: plain(s['enum']) };
      return field;
    default:
      return field;
  }
}

/** An option title without rho's "(Recommended)" suffix, which shows as a label. */
export function recommended(title: string) {
  const name = title.replace(/\s*\(Recommended\)$/, '');
  return { name, recommended: name !== title };
}
