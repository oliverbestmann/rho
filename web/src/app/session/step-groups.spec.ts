import { signal } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import type { Entry } from './session-state';
import { groupSteps } from './step-groups';

const text = (kind: 'user' | 'agent' | 'thought'): Entry => ({ kind, text: signal('') });
const tool = (name?: string): Entry => ({
  kind: 'tool',
  call: signal({ toolCallId: 'c', title: 't', _meta: { rho: { tool: name } } } as acp.ToolCall),
  terminal: signal(undefined),
  end: signal(undefined),
  agent: signal(undefined),
});
const notice = (ends = false): Extract<Entry, { kind: 'tool' }> => ({
  kind: 'tool',
  call: signal({ toolCallId: 'n', title: 'Session idle', _meta: { rho: { notice: true, ends } } }),
  terminal: signal(undefined),
  end: signal(undefined),
  agent: signal(undefined),
});

describe('groupSteps', () => {
  it('groups the thoughts and tool calls between messages', () => {
    const [u, t1, c1, a, c2] = [text('user'), text('thought'), tool(), text('agent'), tool()];
    expect(groupSteps([u, t1, c1, a, c2])).toEqual([
      u,
      { kind: 'steps', steps: [t1, c1] },
      a,
      { kind: 'steps', steps: [c2] },
    ]);
  });

  it('ends a group when the next entry started', () => {
    const [c1, a] = [tool(), { ...text('agent'), at: 5 }];
    expect(groupSteps([c1, a])).toEqual([{ kind: 'steps', steps: [c1], end: 5 }, a]);
  });

  it('keeps ShowImage and ShareFile out of groups', () => {
    const [c1, img, c2] = [tool('Bash'), tool('ShowImage'), tool('Bash')];
    expect(groupSteps([c1, img, c2])).toEqual([
      { kind: 'steps', steps: [c1] },
      img,
      { kind: 'steps', steps: [c2] },
    ]);
  });

  it('shows a notice between messages as an event, during a turn in its group', () => {
    const [a, n1, u, c1, n2] = [text('agent'), notice(), text('user'), tool(), notice()];
    expect(groupSteps([a, n1, u, c1, n2])).toEqual([
      a,
      { kind: 'event', tool: n1 },
      u,
      { kind: 'steps', steps: [c1, n2] },
    ]);
  });

  it('shows a notice that ends a turn after its group', () => {
    const [c1, n] = [tool(), notice(true)];
    expect(groupSteps([c1, n])).toEqual([
      { kind: 'steps', steps: [c1] },
      { kind: 'event', tool: n },
    ]);
  });
});
