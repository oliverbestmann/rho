import type * as acp from '@agentclientprotocol/sdk';
import { agentResult, blockText, rhoTool, SessionState } from './session-state';

describe('SessionState', () => {
  it('merges chunks of the same kind and tool call updates', () => {
    const s = new SessionState();
    s.apply({ sessionUpdate: 'user_message_chunk', content: { type: 'text', text: 'hi' } });
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Hel' } });
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'lo' } });
    s.apply({
      sessionUpdate: 'tool_call',
      toolCallId: 't1',
      title: 'Read a',
      status: 'in_progress',
      kind: 'read',
    });
    s.apply({
      sessionUpdate: 'tool_call_update',
      toolCallId: 't1',
      status: 'completed',
      title: null,
    });
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'done' } });

    const e = s.entries();
    expect(e.map((x) => x.kind)).toEqual(['user', 'agent', 'tool', 'agent']);
    expect(e[1].kind === 'agent' && e[1].text()).toBe('Hello');
    const call = e[2].kind === 'tool' ? e[2].call() : undefined;
    expect(call).toMatchObject({ title: 'Read a', status: 'completed', kind: 'read' });
  });

  it('restores kept updates without updates of calls before them', () => {
    const s = new SessionState();
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'old' } });
    s.restore(
      [
        { sessionUpdate: 'tool_call_update', toolCallId: 'early', status: 'completed' },
        { sessionUpdate: 'tool_call', toolCallId: 't1', title: 'Read a' },
        { sessionUpdate: 'tool_call_update', toolCallId: 't1', status: 'completed' },
      ],
      true,
    );
    const e = s.entries();
    expect(e.map((x) => x.kind)).toEqual(['tool']);
    expect(e[0].kind === 'tool' && e[0].call().status).toBe('completed');
    expect(s.earlier()).toBe(true);
  });

  it('keeps each note apart from agent text', () => {
    const s = new SessionState();
    const note = { sessionUpdate: 'agent_message_chunk', _meta: { rho: { note: true } } } as const;
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'a' } });
    s.apply({ ...note, content: { type: 'text', text: 'n1' } });
    s.apply({ ...note, content: { type: 'text', text: 'n2' } });
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'b' } });

    const e = s.entries();
    expect(e.map((x) => x.kind)).toEqual(['agent', 'note', 'note', 'agent']);
    expect(e.map((x) => (x.kind === 'tool' ? '' : x.text()))).toEqual(['a', 'n1', 'n2', 'b']);
  });

  it('keeps the class of a hint note', () => {
    const s = new SessionState();
    s.apply({
      sessionUpdate: 'agent_message_chunk',
      content: { type: 'text', text: 'h' },
      _meta: { rho: { note: true, class: 'hint' } },
    });
    const e = s.entries()[0];
    expect(e.kind === 'note' && e.cls).toBe('hint');
  });

  it('keeps a resent tool call in place', () => {
    const s = new SessionState();
    s.apply({ sessionUpdate: 'tool_call', toolCallId: 't1', title: 'Bash', status: 'in_progress' });
    s.apply({ sessionUpdate: 'tool_call', toolCallId: 't1', title: 'Bash', status: 'in_progress' });
    expect(s.entries().length).toBe(1);
  });

  it('keeps the tool name from the tool call over updates', () => {
    const s = new SessionState();
    s.apply({
      sessionUpdate: 'tool_call',
      toolCallId: 't1',
      title: 'chart',
      _meta: { rho: { tool: 'ShowImage' } },
    });
    s.apply({
      sessionUpdate: 'tool_call_update',
      toolCallId: 't1',
      status: 'completed',
      _meta: { other: 1 },
    });
    expect(rhoTool(s.call('t1')!)).toBe('ShowImage');
  });

  it('collects terminal output from meta', () => {
    const s = new SessionState();
    const meta = (data: string) => ({ terminal_output: { terminal_id: 't1', data } });
    s.apply({
      sessionUpdate: 'tool_call',
      toolCallId: 't1',
      title: 'Bash',
      _meta: { terminal_info: { terminal_id: 't1', cwd: '/w' } },
    });
    s.apply({ sessionUpdate: 'tool_call_update', toolCallId: 't1', _meta: meta('$ ls\n') });
    s.apply({ sessionUpdate: 'tool_call_update', toolCallId: 't1', _meta: meta('a\n') });
    const e = s.entries()[0];
    expect(e.kind === 'tool' ? e.terminal() : undefined).toBe('$ ls\na\n');
  });

  it('follows rho running in session info meta', () => {
    const s = new SessionState();
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { running: true } } });
    expect(s.running()).toBe(true);
    s.apply({ sessionUpdate: 'session_info_update', title: 'T' });
    expect(s.running()).toBe(true);
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { running: false } } });
    expect(s.running()).toBe(false);
  });

  it('follows an API run in session info meta', () => {
    const s = new SessionState();
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { api_run: true } } });
    expect(s.apiRun()).toBe(true);
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { running: false } } });
    expect(s.apiRun()).toBe(true);
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { api_run: false } } });
    expect(s.apiRun()).toBe(false);
  });

  it('follows the queue in session info meta', () => {
    const s = new SessionState();
    const queue = [{ id: 1, text: 'two' }];
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { queue } } });
    expect(s.queue()).toEqual(queue);
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { running: true } } });
    expect(s.queue()).toEqual(queue);
    s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { queue: [] } } });
    expect(s.queue()).toEqual([]);
  });

  it('keeps the last cursor and starts over on a reset', () => {
    const s = new SessionState();
    const cursor = { transcript: 'a', entry: 0, len: 2 };
    s.receive({
      sessionId: 's',
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Hi' } },
      _meta: { rho: { cursor } },
    });
    s.receive({ sessionId: 's', update: { sessionUpdate: 'usage_update', used: 1, size: 2 } });
    expect(s.cursor).toEqual(cursor);
    s.receive({
      sessionId: 's',
      update: { sessionUpdate: 'session_info_update', _meta: { rho: { reset: true } } },
    });
    expect(s.entries()).toEqual([]);
  });

  it('dates steps with the at before them and puts the turn usage on the answer', () => {
    const s = new SessionState();
    const at = (ms: number) =>
      s.apply({ sessionUpdate: 'session_info_update', _meta: { rho: { at: ms } } });
    at(1000);
    s.apply({ sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text: 'hm' } });
    at(3000);
    s.apply({ sessionUpdate: 'tool_call', toolCallId: 't1', title: 'Read', status: 'in_progress' });
    at(3500);
    s.apply({ sessionUpdate: 'tool_call_update', toolCallId: 't1', status: 'completed' });
    s.apply({ sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'done' } });
    const turn = { requests: 2, prompt: 2030, output: 12, cost: 0.01 };
    s.apply({
      sessionUpdate: 'tool_call',
      toolCallId: 'notice-1',
      title: 'Turn: 2 requests',
      _meta: { rho: { turn } },
    });

    const [thought, call, answer] = s.entries();
    expect(s.entries().length).toBe(3);
    expect(thought.kind === 'thought' && thought.at).toBe(1000);
    expect(call.kind === 'tool' && [call.at, call.end()]).toEqual([3000, 3500]);
    // Not dated: no at came right before it.
    expect(answer.kind === 'agent' && [answer.at, answer.turn?.()]).toEqual([undefined, turn]);
  });

  it('keeps sub agent progress and reads an agent result', () => {
    const s = new SessionState();
    const meta = { rho: { tool: 'Agent' } };
    s.apply({ sessionUpdate: 'tool_call', toolCallId: 'a', title: 'Find x', _meta: meta });
    const recent = [{ tool: 'Read', title: 'src/x.rs' }];
    const agent = { session: 's1', steps: 4, recent, cost: 0.01 };
    s.apply({ sessionUpdate: 'tool_call_update', toolCallId: 'a', _meta: { rho: { agent } } });
    const e = s.entries()[0];
    expect(e.kind === 'tool' && e.agent()).toEqual(agent);

    const text = 'Agent session s1 (14 steps, 0.05 USD):\nIt is in **x.rs**.';
    const content = [{ type: 'content' as const, content: { type: 'text' as const, text } }];
    const call = { toolCallId: 'a', title: 'Find x', _meta: meta, content };
    expect(agentResult(call)).toEqual({
      session: 's1',
      steps: 14,
      cost: 0.05,
      text: 'It is in **x.rs**.',
    });
    const started = 'Agent session s2 (background task 1): started. Its answer arrives later.';
    const bg = {
      ...call,
      content: [{ type: 'content' as const, content: { type: 'text' as const, text: started } }],
    };
    expect(agentResult(bg)).toEqual({ session: 's2', text: started });
    expect(agentResult({ ...call, _meta: {} })).toBeUndefined();
  });

  it('keeps the call when only terminal output comes', () => {
    const s = new SessionState();
    s.apply({ sessionUpdate: 'tool_call', toolCallId: 'a', title: 'Run', status: 'in_progress' });
    const e = s.entries()[0];
    const before = e.kind === 'tool' && e.call();
    s.apply({
      sessionUpdate: 'tool_call_update',
      toolCallId: 'a',
      status: 'in_progress',
      _meta: { terminal_output: { data: 'x' } },
    });
    expect(e.kind === 'tool' && e.call()).toBe(before);
    expect(e.kind === 'tool' && e.terminal()).toBe('x');
    s.apply({ sessionUpdate: 'tool_call_update', toolCallId: 'a', status: 'completed' });
    expect(e.kind === 'tool' && e.call().status).toBe('completed');
  });

  it('renders an image block as a markdown data URL', () => {
    const md = blockText({ type: 'image', mimeType: 'image/png', data: 'AAAA' });
    expect(md.trim()).toBe('![image](data:image/png;base64,AAAA)');
  });

  it('keeps two user messages in a row apart, and images with their text', () => {
    const state = new SessionState();
    const text = (t: string, start = false): acp.SessionUpdate => ({
      sessionUpdate: 'user_message_chunk',
      content: { type: 'text', text: t },
      ...(start && { _meta: { rho: { start } } }),
    });
    const image = { type: 'image' as const, mimeType: 'image/png', data: 'AA' };
    state.apply(text('look at ', true));
    state.apply(text('this'));
    state.apply({ sessionUpdate: 'user_message_chunk', content: image });
    state.apply(text('and that', true));
    const users = state.entries().map((e) => (e.kind === 'user' ? e.text() : ''));
    expect(users).toEqual(['look at this\n\n![image](data:image/png;base64,AA)\n\n', 'and that']);
  });
});
