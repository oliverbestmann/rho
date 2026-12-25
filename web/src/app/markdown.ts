import { Pipe, PipeTransform } from '@angular/core';
import { Marked, Renderer, type Tokens } from 'marked';
import { escapeHtml } from './text';

const DIFF_LINES: Record<string, string> = { '+': 'add', '-': 'del', '@': 'hunk' };

/**
 * An image from the network, which must not load by itself: its URL can carry data of the session
 * away, and a request reaches hosts in the user's network.
 */
const isRemote = (href: string) => !/^data:image\//i.test(href);

/** The text shown for a remote image. */
const imageText = ({ raw, text, href }: Tokens.Image): Tokens.Text => ({
  type: 'text',
  raw,
  text: `Image: ${text || href}`,
});

const marked = new Marked({
  gfm: true,
  // Raw HTML (like the `<file uri=...>` blocks of prompts) is shown as text, not rendered.
  renderer: {
    html: ({ text }) => escapeHtml(text),
    // Diff lines as blocks with a class each, for added/removed colours.
    code({ text, lang, raw }) {
      // A fence still streaming in has no language, so it is highlighted once closed.
      if (lang && !/\n *(`{3,}|~{3,})\s*$/.test(raw)) {
        return `<pre><code>${escapeHtml(text)}</code></pre>\n`;
      }
      if (lang !== 'diff') return false;
      const lines = text
        .split('\n')
        .map((l) => `<span class="${DIFF_LINES[l[0]] ?? 'ctx'}">${escapeHtml(l)}</span>`);
      return `<pre><code class="language-diff">${lines.join('')}</code></pre>\n`;
    },
    // Links open in a new tab, so the session stays open; session links open in the app.
    link(token) {
      // No link in a link, as in `[![badge](image)](page)`.
      const tokens = token.tokens.map((t) =>
        t.type === 'image' && isRemote(t.href) ? imageText(t as Tokens.Image) : t,
      );
      const html = Renderer.prototype.link.call(this, { ...token, tokens }) as string;
      if (token.href.startsWith(SESSION_LINK)) return html;
      return html.replace(/^<a /, '<a target="_blank" rel="noopener noreferrer" ');
    },
    image(token) {
      if (!isRemote(token.href)) return false;
      const { raw, href, title, text } = token;
      return this.link({ type: 'link', raw, href, title, text, tokens: [imageText(token)] });
    },
    // Angular strips `<input>`, so task list boxes are characters.
    checkbox: ({ checked }) => (checked ? '☑ ' : '☐ '),
  },
});

/** The path of links to a session, which `ChatMessage` opens with the router. */
export const SESSION_LINK = '/session/';

/**
 * Turns `@<session id>` mentions into markdown links named `@<title>`, or the id's start if the
 * title is unknown.
 * shortcut: also inside code; skip code spans if ids in code show up.
 */
export function linkSessions(text: string, title: (id: string) => string | undefined): string {
  return text.replace(
    /@([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})/g,
    (_, id: string) => {
      const name = (title(id) ?? id.slice(0, 8)).replace(/[[\]\\]/g, '\\$&');
      return `[@${name}](${SESSION_LINK}${id})`;
    },
  );
}

/** Shows uploads (ADR 0101) by their name instead of their path in rho's cache. */
export function shortUploads(text: string): string {
  return text.replace(/`\/[^`\n]*\/rho\/uploads\/[0-9a-f]{32}\/([^`/\n]+)`/g, '`$1`');
}

/** Markdown to HTML; Angular's [innerHTML] sanitizer strips anything unsafe. */
@Pipe({ name: 'markdown' })
export class MarkdownPipe implements PipeTransform {
  transform(text: string): string {
    return marked.parse(text, { async: false });
  }
}
