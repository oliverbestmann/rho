import type * as acp from '@agentclientprotocol/sdk';
import { Cursor, extend, Stored } from './history-db';

const text = (t: string): acp.SessionUpdate => ({
  sessionUpdate: 'agent_message_chunk',
  content: { type: 'text', text: t },
});
const out = (data: string, more = {}): acp.SessionUpdate => ({
  sessionUpdate: 'tool_call_update',
  toolCallId: 'c',
  ...more,
  _meta: { terminal_output: { terminal_id: 'c', data } },
});
const at = (entry: number, len: number, transcript = 't', start = 0): Cursor => ({
  transcript,
  entry,
  len,
  start,
});

/** The entries kept after `updates`, and where the copy ends. */
function keep(...updates: [acp.SessionUpdate, Cursor][]) {
  let end: Cursor | undefined;
  let last: Stored | undefined;
  const kept = new Map<number, acp.SessionUpdate>();
  for (const [update, cursor] of updates) {
    const next = extend('k', end, last, update, cursor);
    if (!next) continue;
    kept.set(next.entry, next.update);
    last = next;
    end = cursor;
  }
  return { kept: [...kept.values()], end };
}

describe('extend', () => {
  it('appends chunks that follow what is kept, counting bytes', () => {
    const { kept, end } = keep([text('hé'), at(0, 3)], [text('llo'), at(0, 6)]);
    expect(kept).toEqual([text('héllo')]);
    expect(end?.len).toBe(6);
  });

  it('skips what another tab wrote already', () => {
    const { kept } = keep(
      [text('hello'), at(0, 5)],
      [text('lo'), at(0, 5)],
      // A replay of the rest that starts before what is kept.
      [text('lo you'), at(0, 9)],
      [text('next'), at(1, 4)],
      [text('hello'), at(0, 5)],
    );
    expect(kept).toEqual([text('hello you'), text('next')]);
  });

  it('leaves no holes: the copy ends before what is missing', () => {
    const { kept, end } = keep(
      // Live, before the replay from the start.
      [text('new'), at(7, 3)],
      [text('hello'), at(0, 5)],
      [text('!'), at(0, 9)],
      [text('later'), at(2, 5)],
    );
    expect(kept).toEqual([text('hello')]);
    expect(end).toEqual(at(0, 5));
  });

  it('starts over with another transcript, from its first entry', () => {
    const first: [acp.SessionUpdate, Cursor] = [text('old'), at(0, 3)];
    expect(keep(first, [text('x'), at(6, 1, 'u', 5)]).end?.transcript).toBe('t');
    expect(keep(first, [text('x'), at(5, 1, 'u', 5)]).end?.transcript).toBe('u');
  });

  it('merges terminal output and keeps other updates whole', () => {
    const note: acp.SessionUpdate = { ...text('note'), _meta: { rho: { note: true } } };
    // The end of a failed call: output of its own, and no length.
    const failed = out('exit 3', { status: 'failed' });
    const { kept, end } = keep(
      [out('a'), at(0, 1)],
      [out('b'), at(0, 2)],
      [failed, at(1, 0)],
      [note, at(2, 0)],
    );
    expect(kept).toEqual([out('ab'), failed, note]);
    expect(end?.entry).toBe(2);
  });
});
