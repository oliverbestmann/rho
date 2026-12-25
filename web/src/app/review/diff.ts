import type { HLJSApi } from 'highlight.js';
import { escapeHtml } from '../text';

export interface DiffLine {
  kind: 'add' | 'del' | 'ctx';
  text: string;
  /** Line numbers in the old and the new file; only the sides the line is on. */
  old?: number;
  new?: number;
}

export interface Hunk {
  header: string;
  lines: DiffLine[];
}

export interface DiffFile {
  path: string;
  oldPath: string;
  status: 'modified' | 'added' | 'deleted' | 'renamed';
  binary: boolean;
  hunks: Hunk[];
  adds: number;
  dels: number;
}

const NULL = '/dev/null';

/** The files of a unified diff, from `git diff` or plain `diff -u`. */
export function parseDiff(text: string): DiffFile[] {
  const files: DiffFile[] = [];
  let file: DiffFile | undefined;
  let hunk: Hunk | undefined;
  // Per old side, of which a merge's combined diff has several: the next line number and the
  // lines left in the hunk, as a removed `--- x` line is not a header.
  let olds: { no: number; left: number }[] = [];
  let newLeft = 0;
  let newNo = 0;
  // Of the paths in `---` and `+++` lines; git's `diff.mnemonicPrefix` has others.
  let prefixes = ['a/', 'b/'];
  const start = () => {
    file = {
      path: '',
      oldPath: '',
      status: 'modified',
      binary: false,
      hunks: [],
      adds: 0,
      dels: 0,
    };
    files.push(file);
    hunk = undefined;
    prefixes = ['a/', 'b/'];
    return file;
  };
  for (const line of text.split('\n')) {
    if (hunk && file && (newLeft > 0 || olds.some((o) => o.left > 0))) {
      if (line.startsWith('\\')) continue; // "\ No newline at end of file"
      // One column per old side. Some tools strip the space of an empty context line.
      const marks = line.slice(0, olds.length);
      const kind = marks.includes('-') ? 'del' : marks.includes('+') ? 'add' : 'ctx';
      const inOld = olds.filter((_, i) => (kind === 'del' ? marks[i] === '-' : marks[i] !== '+'));
      hunk.lines.push({
        kind,
        text: line.slice(olds.length),
        old: kind === 'add' ? undefined : inOld[0].no,
        new: kind === 'del' ? undefined : newNo,
      });
      for (const o of inOld) {
        o.no++;
        o.left--;
      }
      if (kind === 'del') file.dels++;
      else {
        newNo++;
        newLeft--;
        if (kind === 'add') file.adds++;
      }
      continue;
    }
    const combined = /^diff --(?:cc|combined) (.*)$/.exec(line);
    if (combined) {
      const f = start();
      f.oldPath = f.path = unquote(combined[1]);
    } else if (line.startsWith('diff --git ')) {
      const f = start();
      // The same name behind two prefixes, quoted or not. A rename has its own lines.
      const m = /^("?)(\w\/)(.*)\1 \1(\w\/)\3\1$/.exec(line.slice('diff --git '.length));
      if (m && m[2] !== m[4]) {
        prefixes = [m[2], m[4]];
        f.oldPath = f.path = unquote(m[1] + m[3] + m[1]);
      }
    } else if (line.startsWith('--- ')) {
      // Without `diff --git`, each file starts here.
      const f = file && !file.hunks.length && !file.binary ? file : start();
      if (f.status === 'renamed') continue;
      f.oldPath = path(line.slice(4), prefixes[0]);
      if (f.oldPath === NULL) f.status = 'added';
    } else if (line.startsWith('+++ ') && file) {
      if (file.status === 'renamed') continue;
      file.path = path(line.slice(4), prefixes[1]);
      if (file.path === NULL) {
        file.status = 'deleted';
        file.path = file.oldPath;
      }
    } else if (line.startsWith('@@') && file) {
      const m = /^@@+((?: -\d+(?:,\d+)?)+) \+(\d+)(?:,(\d+))? @@/.exec(line);
      if (!m) continue;
      olds = m[1]
        .trim()
        .split(' ')
        .map((side) => side.slice(1).split(','))
        .map(([no, left = 1]) => ({ no: +no, left: +left }));
      newNo = +m[2];
      newLeft = +(m[3] ?? 1);
      hunk = { header: line, lines: [] };
      file.hunks.push(hunk);
    } else if (line.startsWith('new file mode') && file) {
      file.status = 'added';
    } else if (line.startsWith('deleted file mode') && file) {
      file.status = 'deleted';
    } else if (/^(rename|copy) from /.test(line) && file) {
      file.status = 'renamed';
      file.oldPath = unquote(line.replace(/^\w+ from /, ''));
    } else if (/^(rename|copy) to /.test(line) && file) {
      file.path = unquote(line.replace(/^\w+ to /, ''));
    } else if ((line.startsWith('Binary files ') || line === 'GIT binary patch') && file) {
      file.binary = true;
    }
  }
  for (const f of files) {
    if (!f.path) f.path = f.oldPath;
  }
  return files;
}

/** A path from a `---`/`+++` line, without its `a/` or `b/` and a trailing date. */
function path(raw: string, prefix: string) {
  const p = unquote(raw.split('\t')[0]);
  return p.startsWith(prefix) ? p.slice(prefix.length) : p;
}

/** A path as it is; git quotes one like `"f\303\274r.txt"`, its bytes in octal. Other escapes stay. */
function unquote(path: string) {
  if (!/^".*"$/.test(path)) return path;
  return path.slice(1, -1).replace(/(?:\\[0-7]{3})+|\\(.)/g, (escape, char?: string) => {
    if (char) return char === '"' || char === '\\' ? char : escape;
    const bytes = escape.slice(1).split('\\');
    return new TextDecoder().decode(Uint8Array.from(bytes, (b) => parseInt(b, 8)));
  });
}

/** The highlight.js language for a file, by extension or name; undefined if unknown. */
export function language(hljs: HLJSApi, path: string) {
  const name = path.split('/').pop()!.toLowerCase();
  const ext = name.includes('.') ? name.split('.').pop()! : name;
  return [ext, name].find((l) => hljs.getLanguage(l));
}

/** The diff lines of a file, over all hunks. */
export const lineCount = (file: DiffFile) => file.hunks.reduce((n, h) => n + h.lines.length, 0);

/**
 * The HTML of every line, by hunk. Each hunk's old and new side are highlighted
 * as one text, so strings and comments over several lines come out right.
 */
export function highlightFile(hljs: HLJSApi | undefined, file: DiffFile): string[][] {
  // Highlighting blocks the page, for a second at 50,000 lines on a desktop.
  const lang = hljs && lineCount(file) <= 5_000 && language(hljs, file.path);
  const html = (lines: DiffLine[]) => {
    const text = lines.map((l) => l.text).join('\n');
    return lang
      ? splitLines(hljs!.highlight(text, { language: lang, ignoreIllegals: true }).value)
      : lines.map((l) => escapeHtml(l.text));
  };
  return file.hunks.map((h) => {
    const [oldHtml, newHtml] = [
      html(h.lines.filter((l) => l.kind !== 'add')),
      html(h.lines.filter((l) => l.kind !== 'del')),
    ];
    let [o, n] = [0, 0];
    // Context lines take the new side's HTML; it is the same text.
    return h.lines.map((l) =>
      l.kind === 'del' ? oldHtml[o++] : (l.kind === 'ctx' && o++, newHtml[n++]),
    );
  });
}

/**
 * highlight.js HTML split into lines; spans open at a line break are closed
 * at its end and opened again on the next line.
 */
export function splitLines(html: string): string[] {
  const out: string[] = [];
  const open: string[] = [];
  let line = '';
  for (const part of html.split(/(<span[^>]*>|<\/span>|\n)/)) {
    if (part === '\n') {
      out.push(line + '</span>'.repeat(open.length));
      line = open.join('');
    } else if (part.startsWith('<span')) {
      open.push(part);
      line += part;
    } else if (part === '</span>') {
      open.pop();
      line += part;
    } else line += part;
  }
  out.push(line + '</span>'.repeat(open.length));
  return out;
}
