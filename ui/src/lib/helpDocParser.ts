export type InlineSpan =
  | { type: 'text'; text: string }
  | { type: 'code'; text: string }
  | { type: 'strong'; children: InlineSpan[] }
  | { type: 'em'; children: InlineSpan[] }
  | { type: 'link'; text: string; href: string };

export type DocListItem = {
  spans: InlineSpan[];
  children: DocListItem[];
};

export type DocBlock =
  | { type: 'heading'; level: 3 | 4; text: string; id: string }
  | { type: 'paragraph'; spans: InlineSpan[] }
  | { type: 'callout'; tone: 'tip' | 'note' | 'important' | 'warning'; title: string; spans: InlineSpan[] }
  | { type: 'code'; lang: string; code: string }
  | { type: 'table'; headers: InlineSpan[][]; rows: InlineSpan[][][] }
  | { type: 'list'; items: DocListItem[] }
  | { type: 'details'; summary: string; blocks: DocBlock[] };

export type DocSubsection = {
  id: string;
  title: string;
  blocks: DocBlock[];
  searchText: string;
};

export type DocChapter = {
  id: string;
  tabLabel: string;
  title: string;
  introBlocks: DocBlock[];
  subsections: DocSubsection[];
};

export type ParsedManual = {
  title: string;
  introBlocks: DocBlock[];
  chapters: DocChapter[];
};

export function parseInline(raw: string): InlineSpan[] {
  const spans: InlineSpan[] = [];
  const src = raw.replace(/\\\|/g, '|');
  let i = 0;
  let buf = '';

  const flush = () => {
    if (buf) {
      spans.push({ type: 'text', text: buf });
      buf = '';
    }
  };

  while (i < src.length) {
    if (src[i] === '`') {
      const end = src.indexOf('`', i + 1);
      if (end !== -1) {
        flush();
        spans.push({ type: 'code', text: src.slice(i + 1, end) });
        i = end + 1;
        continue;
      }
    }

    if (src.startsWith('**', i)) {
      const end = src.indexOf('**', i + 2);
      if (end !== -1) {
        flush();
        spans.push({ type: 'strong', children: parseInline(src.slice(i + 2, end)) });
        i = end + 2;
        continue;
      }
    }

    if (src[i] === '[' && !src.startsWith('[!', i)) {
      const closeBracket = src.indexOf(']', i + 1);
      if (closeBracket !== -1 && src[closeBracket + 1] === '(') {
        const closeParen = src.indexOf(')', closeBracket + 2);
        if (closeParen !== -1) {
          flush();
          spans.push({
            type: 'link',
            text: src.slice(i + 1, closeBracket),
            href: src.slice(closeBracket + 2, closeParen),
          });
          i = closeParen + 1;
          continue;
        }
      }
    }

    if (src[i] === '*' && !src.startsWith('**', i)) {
      const end = src.indexOf('*', i + 1);
      if (end !== -1 && end > i + 1 && !src.slice(i + 1, end).includes('\n')) {
        flush();
        spans.push({ type: 'em', children: parseInline(src.slice(i + 1, end)) });
        i = end + 1;
        continue;
      }
    }

    buf += src[i];
    i += 1;
  }

  flush();
  return spans;
}

function splitTableRow(line: string): string[] {
  const trimmed = line.trim().replace(/^\|/, '').replace(/\|$/, '');
  const cells: string[] = [];
  let cur = '';
  for (let i = 0; i < trimmed.length; i++) {
    if (trimmed[i] === '\\' && trimmed[i + 1] === '|') {
      cur += '|';
      i += 1;
    } else if (trimmed[i] === '|') {
      cells.push(cur.trim());
      cur = '';
    } else {
      cur += trimmed[i];
    }
  }
  cells.push(cur.trim());
  return cells;
}

function isTableSeparator(line: string): boolean {
  const t = line.trim();
  if (!t.startsWith('|') && !t.includes('|')) return false;
  const cells = splitTableRow(t);
  return cells.length > 0 && cells.every((c) => /^:?-{2,}:?$/.test(c));
}

function slugify(text: string): string {
  return text
    .toLowerCase()
    .replace(/`/g, '')
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-|-$/g, '');
}

function stripInlineFormatting(raw: string): string {
  return raw
    .replace(/\\\|/g, '|')
    .replace(/`([^`]+)`/g, '$1')
    .replace(/\*\*([^*]+)\*\*/g, '$1')
    .replace(/\*([^*]+)\*/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1');
}

function parseBlocks(lines: string[]): DocBlock[] {
  const blocks: DocBlock[] = [];
  let i = 0;

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (!trimmed || trimmed === '---') {
      i += 1;
      continue;
    }

    // <details> collapsible block
    if (trimmed.startsWith('<details')) {
      i += 1;
      let summary = 'Details';
      const inner: string[] = [];
      while (i < lines.length && !lines[i].trim().startsWith('</details>')) {
        const cur = lines[i].trim();
        const sm = cur.match(/^<summary>([\s\S]*?)<\/summary>$/);
        if (sm) {
          summary = stripInlineFormatting(sm[1].trim());
        } else {
          inner.push(lines[i]);
        }
        i += 1;
      }
      if (i < lines.length && lines[i].trim().startsWith('</details>')) {
        i += 1;
      }
      blocks.push({
        type: 'details',
        summary,
        blocks: parseBlocks(inner),
      });
      continue;
    }

    // Fenced code block
    if (trimmed.startsWith('```')) {
      const lang = trimmed.slice(3).trim() || 'text';
      i += 1;
      const codeLines: string[] = [];
      while (i < lines.length && !lines[i].trim().startsWith('```')) {
        codeLines.push(lines[i]);
        i += 1;
      }
      if (i < lines.length) i += 1;
      blocks.push({
        type: 'code',
        lang,
        code: codeLines.join('\n'),
      });
      continue;
    }

    // GFM callout or blockquote
    if (trimmed.startsWith('>')) {
      const quoteLines: string[] = [];
      while (i < lines.length && lines[i].trim().startsWith('>')) {
        quoteLines.push(lines[i].trim().replace(/^>\s?/, ''));
        i += 1;
      }
      let tone: 'tip' | 'note' | 'important' | 'warning' = 'note';
      let title = 'Note';
      const first = quoteLines[0] ?? '';
      const alertMatch = first.match(/^\[!(TIP|NOTE|IMPORTANT|WARNING)\]\s*(.*)$/i);
      if (alertMatch) {
        const kind = alertMatch[1].toUpperCase();
        if (kind === 'TIP') {
          tone = 'tip';
          title = 'Tip';
        } else if (kind === 'IMPORTANT') {
          tone = 'important';
          title = 'Important';
        } else if (kind === 'WARNING') {
          tone = 'warning';
          title = 'Warning';
        } else {
          tone = 'note';
          title = 'Note';
        }
        quoteLines[0] = alertMatch[2] ?? '';
      }
      const text = quoteLines.filter(Boolean).join(' ');
      blocks.push({
        type: 'callout',
        tone,
        title,
        spans: parseInline(text),
      });
      continue;
    }

    // H3 / H4 subheadings
    if (trimmed.startsWith('#### ') || trimmed.startsWith('### ')) {
      const level = trimmed.startsWith('#### ') ? 4 : 3;
      const rawTitle = trimmed.slice(level + 1).trim();
      blocks.push({
        type: 'heading',
        level,
        text: rawTitle,
        id: slugify(rawTitle),
      });
      i += 1;
      continue;
    }

    // Markdown Table
    if (
      trimmed.startsWith('|') &&
      i + 1 < lines.length &&
      isTableSeparator(lines[i + 1])
    ) {
      const headers = splitTableRow(line).map((c) => parseInline(c));
      i += 2;
      const rows: InlineSpan[][][] = [];
      while (i < lines.length && lines[i].trim().startsWith('|')) {
        rows.push(splitTableRow(lines[i]).map((c) => parseInline(c)));
        i += 1;
      }
      blocks.push({ type: 'table', headers, rows });
      continue;
    }

    // Unordered list (supports 2-space indented nested items)
    if (/^-\s+/.test(trimmed)) {
      const items: DocListItem[] = [];
      while (i < lines.length) {
        const cur = lines[i];
        const topMatch = cur.match(/^-\s+(.*)$/);
        const subMatch = cur.match(/^\s{2,}-\s+(.*)$/);
        if (topMatch) {
          items.push({ spans: parseInline(topMatch[1]), children: [] });
          i += 1;
        } else if (subMatch && items.length > 0) {
          items[items.length - 1].children.push({
            spans: parseInline(subMatch[1]),
            children: [],
          });
          i += 1;
        } else {
          break;
        }
      }
      blocks.push({ type: 'list', items });
      continue;
    }

    // Paragraph (stop at next structural block)
    const paraLines: string[] = [];
    while (i < lines.length) {
      const t = lines[i].trim();
      if (
        !t ||
        t === '---' ||
        t.startsWith('#') ||
        t.startsWith('```') ||
        t.startsWith('>') ||
        t.startsWith('<details') ||
        t.startsWith('</details') ||
        /^-\s+/.test(t) ||
        (t.startsWith('|') && i + 1 < lines.length && isTableSeparator(lines[i + 1]))
      ) {
        break;
      }
      paraLines.push(t);
      i += 1;
    }
    if (paraLines.length > 0) {
      blocks.push({
        type: 'paragraph',
        spans: parseInline(paraLines.join(' ')),
      });
    }
  }

  return blocks;
}

const CHAPTER_SHORT_LABELS: Record<string, string> = {
  '1': 'CLI Reference',
  '2': 'MCP Architecture',
  '3': 'MCP Tools (39)',
  '4': 'Resources & Prompts',
  '5': 'Errors & Recipes',
};

export function parseCliAndMcpManual(markdown: string): ParsedManual {
  const lines = markdown.replace(/\r\n/g, '\n').split('\n');
  let title = 'apdt CLI & MCP Reference';
  const introLines: string[] = [];

  type RawChapter = { id: string; tabLabel: string; title: string; lines: string[] };
  const rawChapters: RawChapter[] = [];
  let current: RawChapter | null = null;
  let skippingToc = false;

  for (const line of lines) {
    const trimmed = line.trim();
    if (!current && rawChapters.length === 0 && trimmed.startsWith('# ')) {
      title = stripInlineFormatting(trimmed.slice(2).trim());
      continue;
    }
    if (!current && trimmed === '## Table of Contents') {
      skippingToc = true;
      continue;
    }
    if (trimmed.startsWith('## ')) {
      skippingToc = false;
      const rawHeading = trimmed.slice(3).trim();
      const numMatch = rawHeading.match(/^(\d+)\.\s*(.*)$/);
      const num = numMatch ? numMatch[1] : String(rawChapters.length + 1);
      const cleanTitle = stripInlineFormatting(rawHeading);
      current = {
        id: `ch-${num}-${slugify(cleanTitle)}`,
        tabLabel: CHAPTER_SHORT_LABELS[num] ?? cleanTitle,
        title: cleanTitle,
        lines: [],
      };
      rawChapters.push(current);
      continue;
    }
    if (skippingToc) {
      continue;
    }
    if (current) {
      current.lines.push(line);
    } else {
      introLines.push(line);
    }
  }

  const chapters: DocChapter[] = rawChapters.map((ch) => {
    const subStartLines: { title: string; lines: string[] }[] = [];
    const preLines: string[] = [];
    let activeSub: { title: string; lines: string[] } | null = null;
    let inCodeFence = false;

    for (const l of ch.lines) {
      const t = l.trim();
      if (t.startsWith('```')) {
        inCodeFence = !inCodeFence;
      }
      if (!inCodeFence && t.startsWith('### ')) {
        const subTitle = stripInlineFormatting(t.slice(4).trim());
        activeSub = { title: subTitle, lines: [] };
        subStartLines.push(activeSub);
      } else if (activeSub) {
        activeSub.lines.push(l);
      } else {
        preLines.push(l);
      }
    }

    const subsections: DocSubsection[] = subStartLines.map((sub) => {
      const plainSearch = [sub.title, ...sub.lines].join('\n').toLowerCase();
      return {
        id: slugify(sub.title),
        title: sub.title,
        blocks: parseBlocks(sub.lines),
        searchText: plainSearch,
      };
    });

    return {
      id: ch.id,
      tabLabel: ch.tabLabel,
      title: ch.title,
      introBlocks: parseBlocks(preLines),
      subsections,
    };
  });

  return {
    title,
    introBlocks: parseBlocks(introLines),
    chapters,
  };
}
