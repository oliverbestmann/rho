import { signal } from '@angular/core';
import type * as acp from '@agentclientprotocol/sdk';
import type { Entry } from './session-state';
import { groupSteps, tailLines } from './steps';

const text = (kind: 'user' | 'agent' | 'thought'): Entry => ({ kind, text: signal('') });
const tool = (name?: string): Entry => ({
  kind: 'tool',
  call: signal({ toolCallId: 'c', title: 't', _meta: { rho: { tool: name } } } as acp.ToolCall),
  terminal: signal(undefined),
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

  it('keeps ShowImage and ShareFile out of groups', () => {
    const [c1, img, c2] = [tool('Bash'), tool('ShowImage'), tool('Bash')];
    expect(groupSteps([c1, img, c2])).toEqual([
      { kind: 'steps', steps: [c1] },
      img,
      { kind: 'steps', steps: [c2] },
    ]);
  });
});

describe('tailLines', () => {
  it('keeps the last lines without colour codes or overwritten progress', () => {
    const output = '\x1b[32mok\x1b[0m one\n\ntwo\n10%\r50%\r100%\nthree\r\n';
    expect(tailLines(output, 3)).toBe('two\n100%\nthree');
  });
});
