import * as acp from '@agentclientprotocol/sdk';
import { siRust } from 'simple-icons';
import { imageRefs } from './session-state';
import { hasBody, toolBody, toolIcon, toolLogo } from './tool-body';

const text = (t: string) => ({
  type: 'content' as const,
  content: { type: 'text' as const, text: t },
});

describe('toolIcon', () => {
  const call = (kind: acp.ToolKind, extra: Partial<acp.ToolCall> = {}): acp.ToolCall => ({
    toolCallId: 't',
    title: 'x',
    kind,
    ...extra,
  });

  it('shows the file type for reads and edits', () => {
    expect(toolIcon(call('read', { locations: [{ path: '/w/README.md' }] }))).toBe('markdown');
    expect(toolIcon(call('edit', { locations: [{ path: '/w/main.RS' }] }))).toBe('code');
    expect(toolIcon(call('edit', { locations: [{ path: '/w/Makefile' }] }))).toBe('build');
    expect(toolIcon(call('read', { locations: [{ path: '/w/Dockerfile' }] }))).toBe(
      'deployed_code',
    );
    expect(toolIcon(call('read', { locations: [{ path: '/w/.gitignore' }] }))).toBe('commit');
    expect(toolIcon(call('edit', { locations: [{ path: '/w/LICENSE' }] }))).toBe('edit');
    expect(toolIcon(call('read'))).toBe('description');
  });

  it('shows a language logo for code files', () => {
    expect(toolLogo(call('edit', { locations: [{ path: '/w/main.RS' }] }))).toBe(siRust.path);
    expect(toolLogo(call('read', { locations: [{ path: '/w/README.md' }] }))).toBeUndefined();
    expect(toolLogo(call('execute', { locations: [{ path: '/w/main.rs' }] }))).toBeUndefined();
  });

  it('shows a commit icon for git commit and push', () => {
    expect(
      toolIcon(call('execute', { rawInput: { command: 'git add . && git commit -m x' } })),
    ).toBe('commit');
    expect(toolIcon(call('execute', { rawInput: { command: 'git push' } }))).toBe('commit');
    expect(toolIcon(call('execute', { rawInput: { command: 'git status' } }))).toBe('terminal');
  });
});

describe('toolBody', () => {
  it('is empty for a notice without text, so the card does not expand', () => {
    expect(toolBody({ toolCallId: 'n', title: 'Note', content: [] })).toBe('');
    expect(toolBody({ toolCallId: 'n', title: 'Note' })).toBe('');
    expect(hasBody({ toolCallId: 'n', title: 'Note', content: [text('')] })).toBe(false);
  });

  it('leaves image refs out of the markdown but can still open', () => {
    const ref = {
      type: 'image' as const,
      data: '',
      mimeType: 'image/png',
      uri: 'rho-image:ab',
      _meta: { rho: { width: 4, height: 3 } },
    };
    const call: acp.ToolCall = {
      toolCallId: 'i',
      title: 'ShowImage',
      content: [{ type: 'content', content: ref }],
    };
    expect(toolBody(call)).toBe('');
    expect(hasBody(call)).toBe(true);
    expect(imageRefs(call)).toEqual([{ uri: 'rho-image:ab', width: 4, height: 3 }]);
    // The same array each change detection, so image inputs stay unchanged.
    expect(imageRefs(call)).toBe(imageRefs(call));
  });

  it('shows an edit as diff hunks with context', () => {
    const old = 'a\nb\nc\nd\ne\nf\ng\nh\n';
    const call: acp.ToolCall = {
      toolCallId: 'e',
      title: 'Edit',
      content: [{ type: 'diff', path: '/w/f', oldText: old, newText: old.replace('h', 'H') }],
    };
    expect(hasBody(call)).toBe(true);
    expect(toolBody(call)).toBe('```diff\n@@ -5,4 +5,4 @@\n e\n f\n g\n-h\n+H\n```');
  });

  it('fences shell output after the command block', () => {
    const body = toolBody({
      toolCallId: 't',
      title: 'Bash ls',
      kind: 'execute',
      content: [text('```sh\nls\n```'), text('a ``` b\n# not a heading')],
    });
    expect(body).toBe('```sh\nls\n```\n\n````\na ``` b\n# not a heading\n````');
  });

  it('keeps other tools as markdown', () => {
    const body = toolBody({ toolCallId: 't', title: 'Read', kind: 'read', content: [text('# x')] });
    expect(body).toBe('# x');
  });

  it('shows written content fenced with its extension above the result', () => {
    const body = toolBody({
      toolCallId: 't',
      title: 'Write',
      kind: 'edit',
      locations: [{ path: '/w/main.c' }],
      rawInput: { path: 'main.c', content: 'int x;' },
      content: [text('wrote 6 bytes to main.c')],
    });
    expect(body).toBe('```c\nint x;\n```\n\nwrote 6 bytes to main.c');
  });

  it('shows the submitted JSON result indented above the result', () => {
    const call: acp.ToolCall = {
      toolCallId: 't',
      title: 'SubmitResult',
      _meta: { rho: { tool: 'SubmitResult' } },
      rawInput: { ok: true, tags: ['a'] },
      content: [text('Result accepted')],
    };
    expect(hasBody({ ...call, content: [] })).toBe(true);
    expect(toolBody(call)).toBe(
      '```json\n{\n  "ok": true,\n  "tags": [\n    "a"\n  ]\n}\n```\n\nResult accepted',
    );
  });

  it('fences a read file with its extension', () => {
    const read = (path: string, status: acp.ToolCallStatus = 'completed') =>
      toolBody({
        toolCallId: 't',
        title: 'Read',
        kind: 'read',
        status,
        locations: [{ path }],
        content: [text('# x')],
      });
    expect(read('/w/src/main.RS')).toBe('```rs\n# x\n```');
    expect(read('/w/Makefile')).toBe('```makefile\n# x\n```');
    expect(read('/w/Dockerfile')).toBe('```dockerfile\n# x\n```');
    expect(read('/w/.env')).toBe('```\n# x\n```');
    expect(read('/w/a.rs', 'failed')).toBe('# x');
  });
});
