export type InlineToken = { kind: 'text' | 'code' | 'bold' | 'bold-code'; text: string };

export type NoteBlock =
  | { kind: 'heading'; text: string }
  | { kind: 'bullet'; tokens: InlineToken[] }
  | { kind: 'paragraph'; tokens: InlineToken[] };

export interface ParsedReleaseNotes {
  blocks: NoteBlock[];
  truncated: boolean;
}

/** Tokenize inline `` `code` `` and `**bold**` spans (including nested `` `code` `` inside bold) into safe plain-text tokens. */
export function tokenizeInline(line: string): InlineToken[] {
  const out: InlineToken[] = [];
  const pattern = /(`[^`]+`|\*\*[^*]+\*\*)/g;
  let lastIndex = 0;
  for (const match of line.matchAll(pattern)) {
    const idx = match.index ?? 0;
    if (idx > lastIndex) {
      out.push({ kind: 'text', text: line.slice(lastIndex, idx) });
    }
    const raw = match[0];
    if (raw.startsWith('`') && raw.endsWith('`')) {
      out.push({ kind: 'code', text: raw.slice(1, -1) });
    } else if (raw.startsWith('**') && raw.endsWith('**')) {
      const inner = raw.slice(2, -2);
      const innerCodePattern = /(`[^`]+`)/g;
      let innerIdx = 0;
      for (const cm of inner.matchAll(innerCodePattern)) {
        const cPos = cm.index ?? 0;
        if (cPos > innerIdx) {
          out.push({ kind: 'bold', text: inner.slice(innerIdx, cPos) });
        }
        out.push({ kind: 'bold-code', text: cm[0].slice(1, -1) });
        innerIdx = cPos + cm[0].length;
      }
      if (innerIdx < inner.length) {
        out.push({ kind: 'bold', text: inner.slice(innerIdx) });
      } else if (innerIdx === 0) {
        out.push({ kind: 'bold', text: inner });
      }
    }
    lastIndex = idx + raw.length;
  }
  if (lastIndex < line.length) {
    out.push({ kind: 'text', text: line.slice(lastIndex) });
  }
  return out.length ? out : [{ kind: 'text', text: line }];
}

/** Parse release notes Markdown into safe structured blocks without HTML injection. */
export function parseReleaseNotes(
  raw: string,
  opts?: { maxBlocks?: number },
): ParsedReleaseNotes {
  const allBlocks: NoteBlock[] = [];
  for (const rawLine of raw.split('\n')) {
    const line = rawLine.trim();
    if (!line) continue;
    const heading = line.match(/^#{1,6}\s+(.+)$/);
    if (heading) {
      allBlocks.push({ kind: 'heading', text: heading[1].trim() });
      continue;
    }
    const bullet = line.match(/^[-*]\s+(.+)$/);
    if (bullet) {
      allBlocks.push({ kind: 'bullet', tokens: tokenizeInline(bullet[1].trim()) });
      continue;
    }
    allBlocks.push({ kind: 'paragraph', tokens: tokenizeInline(line) });
  }

  const maxBlocks = opts?.maxBlocks;
  if (!maxBlocks || allBlocks.length <= maxBlocks) {
    return { blocks: allBlocks, truncated: false };
  }

  const sliced = allBlocks.slice(0, maxBlocks);
  while (sliced.length > 0 && sliced[sliced.length - 1].kind === 'heading') {
    sliced.pop();
  }
  return { blocks: sliced, truncated: true };
}
