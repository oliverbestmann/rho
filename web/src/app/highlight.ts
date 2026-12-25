import { Clipboard } from '@angular/cdk/clipboard';
import { afterRenderEffect, Directive, ElementRef, inject, input } from '@angular/core';
import type { HLJSApi } from 'highlight.js';

/**
 * Highlights the `language-*` code blocks in its element. highlight.js, with all
 * its languages, loads on first use, so only when such a block is shown.
 * Unknown languages stay plain. `mermaid` blocks become diagrams. Every code block gets a
 * copy button.
 */
@Directive({ selector: '[appHighlight]' })
export class HighlightCode {
  /** The element's HTML; it runs again when this changes. */
  readonly appHighlight = input<string>();
  private readonly el = inject<ElementRef<HTMLElement>>(ElementRef);

  constructor() {
    const clipboard = inject(Clipboard);
    afterRenderEffect(() => {
      this.appHighlight();
      const el = this.el.nativeElement;
      // First, so diagrams are drawn inside the wrapper.
      el.querySelectorAll('pre').forEach((pre) => addCopyButton(pre, clipboard));
      el.querySelectorAll<HTMLElement>('code.language-mermaid').forEach(drawDiagram);
      const blocks = [
        ...el.querySelectorAll<HTMLElement>(
          'code[class^="language-"]:not(.language-diff, .language-mermaid)',
        ),
      ];
      if (!blocks.length) return;
      // Once loaded, synchronously: a streaming message is rebuilt per chunk,
      // and its finished blocks must not show plain for a frame.
      if (hljs) highlight(hljs, blocks);
      // The blocks stay plain if it fails.
      else loadHighlighter().then((h) => highlight(h, blocks), console.warn);
    });
  }
}

/** Wraps `pre`, which scrolls sideways, so the button stays in its corner. */
function addCopyButton(pre: HTMLPreElement, clipboard: Clipboard) {
  const fence = document.createElement('div');
  fence.className = 'fence';
  pre.replaceWith(fence);
  const button = document.createElement('button');
  button.type = 'button';
  button.className = 'copy';
  button.title = button.ariaLabel = 'Copy code';
  button.innerHTML = '<span class="material-symbols-outlined">content_copy</span>';
  button.onclick = (e) => {
    // Not a tap on the block, which selects it in comment mode.
    e.stopPropagation();
    if (!clipboard.copy(codeText(pre))) return;
    const icon = button.firstElementChild!;
    icon.textContent = 'check';
    setTimeout(() => (icon.textContent = 'content_copy'), 1500);
  };
  fence.append(pre, button);
}

/** The code without its last line break, with which a terminal would run a pasted command. */
function codeText(pre: HTMLElement) {
  // Diff lines are blocks without line breaks, see `markdown.ts`.
  const diff = pre.querySelector('.language-diff');
  if (diff) return [...diff.children].map((line) => line.textContent).join('\n');
  return (pre.textContent ?? '').replace(/\n$/, '');
}

let hljs: HLJSApi | undefined;
let loading: Promise<HLJSApi> | undefined;

/** Loads highlight.js; the session view starts it early so it is ready when needed. */
export function loadHighlighter() {
  return (loading ??= import('highlight.js').then(
    (m) => (hljs = m.default),
    (e) => {
      loading = undefined; // the next block tries again
      throw e;
    },
  ));
}

/** Highlighted HTML by language and code, so a rebuilt block is not highlighted again. */
const cache = new Map<string, string>();
const CACHE_SIZE = 500;

function highlight(hljs: HLJSApi, blocks: HTMLElement[]) {
  for (const block of blocks) {
    const lang = block.className.slice('language-'.length);
    // The block may have been replaced while highlight.js loaded.
    if (!block.isConnected || !hljs.getLanguage(lang)) continue;
    const key = `${lang}\0${block.textContent}`;
    let html = cache.get(key);
    if (html === undefined) {
      html = hljs.highlight(block.textContent, { language: lang, ignoreIllegals: true }).value;
      // shortcut: drops all entries when full, use an LRU if that shows up as rework.
      if (cache.size >= CACHE_SIZE) cache.clear();
      cache.set(key, html);
    }
    block.innerHTML = html; // highlight.js escapes the code
    block.classList.add('hljs');
  }
}

/** The SVG per scheme and source, undefined if it cannot be drawn; a promise while drawing. */
const diagrams = new Map<string, string | undefined | Promise<string | undefined>>();
let mermaid: Promise<typeof import('mermaid').default> | undefined;
let drawn = 0;
// Missing in jsdom.
const dark = globalThis.matchMedia?.('(prefers-color-scheme: dark)');

/**
 * Shows the diagram of a closed ```` ```mermaid ```` block above it and hides the code, which
 * stays for reading aloud. mermaid loads on first use. A diagram that fails stays code.
 */
function drawDiagram(code: HTMLElement) {
  const source = code.textContent ?? '';
  const key = `${dark?.matches}\0${source}`;
  let svg = diagrams.get(key);
  if (!diagrams.has(key)) {
    svg = draw(key, source);
    if (diagrams.size >= CACHE_SIZE) diagrams.clear();
    diagrams.set(key, svg);
  }
  // Once drawn, synchronously, so a streaming message does not flash the code.
  if (svg instanceof Promise) void svg.then((s) => show(code, s));
  else show(code, svg);
}

async function draw(key: string, source: string) {
  let svg: string | undefined;
  let m: Awaited<typeof mermaid>;
  try {
    m = await (mermaid ??= import('mermaid').then((m) => {
      // Without links and images from the network, which would load by themselves.
      m.default.initialize({ securityLevel: 'stricter' });
      // Diagrams on the page take the colours of the new scheme.
      dark?.addEventListener('change', () =>
        document.querySelectorAll<HTMLElement>('code.language-mermaid').forEach(drawDiagram),
      );
      return m.default;
    }));
  } catch {
    // Offline or after an update: the next time the block shows tries again.
    mermaid = undefined;
    diagrams.delete(key);
    return undefined;
  }
  try {
    const config = { theme: 'base' as const, themeVariables: themeVariables() };
    svg = (await m.render(`mermaid-${++drawn}`, source, { config })).svg;
  } catch {
    svg = undefined;
  }
  diagrams.set(key, svg);
  return svg;
}

/**
 * mermaid's theme variables and the app's colour tokens (`--mat-sys-*`) they take. Lists are
 * palettes: `cScale` colours mindmap and timeline sections (`cScaleInv` their lines), `git` gitgraph branches and the
 * mindmap root.
 */
const COLORS: Record<string, string | string[]> = {
  primaryColor: 'primary-container',
  primaryTextColor: 'on-primary-container',
  primaryBorderColor: 'primary',
  secondaryColor: 'secondary-container',
  tertiaryColor: 'tertiary-container',
  background: 'surface',
  lineColor: 'on-surface-variant',
  textColor: 'on-surface',
  noteBkgColor: 'surface-container-highest',
  noteTextColor: 'on-surface',
  noteBorderColor: 'outline-variant',
  pieStrokeColor: 'surface',
  pieOuterStrokeColor: 'outline-variant',
  cScale: ['primary-container', 'secondary-container', 'tertiary-container'],
  cScaleLabel: ['on-primary-container', 'on-secondary-container', 'on-tertiary-container'],
  cScaleInv: ['primary', 'secondary', 'tertiary'],
  git: ['primary', 'secondary', 'tertiary'],
  gitBranchLabel: ['on-primary', 'on-secondary', 'on-tertiary'],
};

/**
 * The base theme's variables from the current scheme; mermaid derives its other colours from
 * them. It needs literal colours, so the tokens are resolved on a probe element.
 */
function themeVariables() {
  const probe = document.body.appendChild(document.createElement('span'));
  const color = (token: string) => {
    probe.style.color = `var(--mat-sys-${token})`;
    return getComputedStyle(probe).color;
  };
  const vars: Record<string, unknown> = {
    darkMode: !!dark?.matches,
    fontFamily: getComputedStyle(document.body).fontFamily,
  };
  for (const [name, token] of Object.entries(COLORS)) {
    vars[name] = Array.isArray(token) ? token.map(color) : color(token);
  }
  probe.remove();
  return vars;
}

function show(code: HTMLElement, svg: string | undefined) {
  const pre = code.parentElement;
  // The block may have been replaced while drawing.
  if (!svg || !code.isConnected || pre?.tagName !== 'PRE') return;
  let diagram = pre.previousElementSibling;
  if (!diagram?.classList.contains('diagram')) {
    diagram = document.createElement('div');
    diagram.className = 'diagram';
    pre.before(diagram);
  }
  diagram.innerHTML = svg; // mermaid's SVG under securityLevel stricter
  pre.hidden = true;
  const expand = diagram.appendChild(document.createElement('button'));
  expand.type = 'button';
  expand.className = 'expand';
  expand.title = expand.ariaLabel = 'Full screen';
  expand.innerHTML = '<span class="material-symbols-outlined">open_in_full</span>';
  expand.onclick = (e) => {
    // Not a tap on the block, which selects it in comment mode.
    e.stopPropagation();
    const detail: Diagram = { source: pre.textContent ?? '', svg };
    expand.dispatchEvent(new CustomEvent('diagram', { bubbles: true, detail }));
  };
}

/**
 * A drawn diagram to show full screen, sent up the DOM as a `diagram` event by its
 * expand button. Components on the way may add `comment`, to comment on its block.
 * A shown image comes as an SVG around the image, with a title and no source.
 */
export interface Diagram {
  source?: string;
  svg: string;
  title?: string;
  comment?: () => void;
}
