// Guard against Tauri `listen()` leaks when a component unmounts before the
// asynchronous `listen()` Promise resolves (v0.7.0 audit FE-03).
//
// Safe patterns inside `useEffect`:
//   1. Store the Promise returned by `listen(...)` and clean up with
//      `return () => { void p.then((u) => u()); }` (or iterate an array of promises).
//   2. Track a cancellation flag (`let disposed = false` / `cancelled` / `active`
//      / `mounted`), set it in the cleanup function, and invoke the resolved
//      unlisten handle immediately if the effect was already disposed.
//
// Unsafe pattern (leaks listeners & closures on fast unmount / StrictMode):
//   `useEffect(() => { let unlisten; listen(...).then(u => { unlisten = u; }); return () => unlisten?.(); }, [])`
//   or `await listen(...)` without checking a disposed flag before saving the handle.

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';

const SRC_ROOT = join(__dirname, '..');

function walkSourceFiles(dir: string, out: string[] = []): string[] {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) {
      walkSourceFiles(p, out);
    } else if ((p.endsWith('.ts') || p.endsWith('.tsx')) && !p.endsWith('.test.ts') && !p.endsWith('.test.tsx')) {
      out.push(p);
    }
  }
  return out;
}

interface ListenViolation {
  file: string;
  line: number;
  reason: string;
}

/** Strip line/block comments while preserving newlines so line numbers stay exact. */
function stripComments(src: string): string {
  let out = '';
  let i = 0;
  while (i < src.length) {
    const ch = src[i];
    const next = src[i + 1];
    if (ch === "'" || ch === '"' || ch === '`') {
      const quote = ch;
      out += ch;
      i++;
      while (i < src.length) {
        const c = src[i];
        out += c;
        if (c === '\\' && i + 1 < src.length) {
          out += src[i + 1];
          i += 2;
          continue;
        }
        i++;
        if (c === quote) break;
      }
      continue;
    }
    if (ch === '/' && next === '/') {
      while (i < src.length && src[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && next === '*') {
      i += 2;
      while (i < src.length && !(src[i] === '*' && src[i + 1] === '/')) {
        if (src[i] === '\n') out += '\n';
        i++;
      }
      i += 2;
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

/** Find matching closing delimiter starting at `openIdx` (skipping string literals). */
function findMatching(src: string, openIdx: number, openCh: string, closeCh: string): number {
  let depth = 0;
  let i = openIdx;
  while (i < src.length) {
    const ch = src[i];
    if (ch === "'" || ch === '"' || ch === '`') {
      const quote = ch;
      i++;
      while (i < src.length) {
        if (src[i] === '\\') {
          i += 2;
          continue;
        }
        if (src[i] === quote) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === openCh) depth++;
    else if (ch === closeCh) {
      depth--;
      if (depth === 0) return i;
    }
    i++;
  }
  return -1;
}

/** Extract every `useEffect(() => { ... })` body with its 1-based start line. */
function extractUseEffectBodies(code: string): Array<{ line: number; body: string }> {
  const results: Array<{ line: number; body: string }> = [];
  const re = /\buseEffect\s*\(/g;
  for (;;) {
    const m = re.exec(code);
    if (!m) break;
    const callStart = m.index;
    const parenOpen = code.indexOf('(', callStart);
    const parenClose = findMatching(code, parenOpen, '(', ')');
    if (parenClose < 0) continue;
    const arrowIdx = code.indexOf('=>', parenOpen);
    if (arrowIdx < 0 || arrowIdx > parenClose) continue;
    const braceOpen = code.indexOf('{', arrowIdx);
    if (braceOpen < 0 || braceOpen > parenClose) continue;
    const braceClose = findMatching(code, braceOpen, '{', '}');
    if (braceClose < 0 || braceClose > parenClose) continue;
    const line = code.slice(0, callStart).split('\n').length;
    results.push({ line, body: code.slice(braceOpen + 1, braceClose) });
  }
  return results;
}

/** Extract top-level `return () => ...` cleanup snippets from a useEffect body. */
function extractCleanupReturns(effectBody: string): string {
  let depth = 0;
  let out = '';
  let i = 0;
  while (i < effectBody.length) {
    const ch = effectBody[i];
    if (ch === "'" || ch === '"' || ch === '`') {
      const quote = ch;
      i++;
      while (i < effectBody.length) {
        if (effectBody[i] === '\\') {
          i += 2;
          continue;
        }
        if (effectBody[i] === quote) {
          i++;
          break;
        }
        i++;
      }
      continue;
    }
    if (ch === '{') {
      depth++;
      i++;
      continue;
    }
    if (ch === '}') {
      depth--;
      i++;
      continue;
    }
    if (depth === 0 && effectBody.startsWith('return', i)) {
      const prev = i > 0 ? effectBody[i - 1] : ' ';
      const after = effectBody[i + 6] ?? ' ';
      if (!/[A-Za-z0-9_$]/.test(prev) && !/[A-Za-z0-9_$]/.test(after)) {
        const rest = effectBody.slice(i + 6).trimStart();
        if (rest.startsWith('(') || rest.startsWith('function')) {
          const brace = effectBody.indexOf('{', i + 6);
          if (brace >= 0) {
            const end = findMatching(effectBody, brace, '{', '}');
            if (end >= 0) {
              out += `${effectBody.slice(i, end + 1)}\n`;
              i = end + 1;
              continue;
            }
          }
          const semi = effectBody.indexOf(';', i + 6);
          out += `${effectBody.slice(i, semi >= 0 ? semi + 1 : effectBody.length)}\n`;
        }
      }
    }
    i++;
  }
  return out;
}

function importsTauriListen(code: string): boolean {
  return /import\s*\{[^}]*\blisten\b[^}]*\}\s*from\s*['"]@tauri-apps\/api\/event['"]/.test(code);
}

function hasCancellationFlag(effectBody: string): boolean {
  return /\b(disposed|cancelled|canceled|isMounted|mounted|active|aborted)\b/.test(effectBody);
}

function findUnsafeListenEffects(rawCode: string, relPath: string): ListenViolation[] {
  const code = stripComments(rawCode);
  if (!importsTauriListen(code)) return [];

  const violations: ListenViolation[] = [];
  for (const { line, body } of extractUseEffectBodies(code)) {
    if (!/\blisten(?:\s*<[^>]+>)?\s*\(/.test(body)) continue;

    const cleanup = extractCleanupReturns(body);
    const hasAwaitedListen = /\bawait\s+listen(?:\s*<[^>]+>)?\s*\(/.test(body);
    const hasChainedThen = /\blisten(?:\s*<[^>]+>)?\s*\([\s\S]*?\)\s*\.then\s*\(/.test(body);
    const hasFlag = hasCancellationFlag(body);
    const cleanupChainsThen = /\.then\s*\(/.test(cleanup);

    if (!cleanup.trim()) {
      violations.push({
        file: relPath,
        line,
        reason: 'useEffect calls listen() without returning a cleanup function',
      });
    } else if (hasAwaitedListen && !hasFlag) {
      violations.push({
        file: relPath,
        line,
        reason: 'useEffect awaits listen() without a disposed/cancelled unmount guard',
      });
    } else if (hasChainedThen && !hasFlag && !cleanupChainsThen) {
      violations.push({
        file: relPath,
        line,
        reason: 'useEffect attaches listen().then(...) without a disposed/cancelled unmount guard',
      });
    } else if (!hasFlag && !cleanupChainsThen) {
      violations.push({
        file: relPath,
        line,
        reason: 'useEffect cleanup neither chains .then() on the listen Promise nor checks a disposed flag',
      });
    }
  }
  return violations;
}

describe('Tauri listen() unmount-cleanup guard', () => {
  it('flags awaited listen() without a disposed flag', () => {
    const buggy = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function Bad() {
        useEffect(() => {
          let unlisten: (() => void) | undefined;
          void (async () => {
            unlisten = await listen('foo', () => {});
          })();
          return () => { unlisten?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(buggy, 'Bad.tsx')).toHaveLength(1);
  });

  it('flags listen().then() that assigns unlisten without a disposed flag', () => {
    const buggy = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function BadThen() {
        useEffect(() => {
          let unlisten: (() => void) | undefined;
          void listen('foo', () => {}).then((fn) => { unlisten = fn; });
          return () => { unlisten?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(buggy, 'BadThen.tsx')).toHaveLength(1);
  });

  it('flags listen() inside useEffect with no cleanup return', () => {
    const buggy = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function BadNoCleanup() {
        useEffect(() => {
          void listen('foo', () => {});
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(buggy, 'BadNoCleanup.tsx')).toHaveLength(1);
  });

  it('accepts Promise-.then cleanup and disposed-guarded await cleanup', () => {
    const good = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function Good() {
        useEffect(() => {
          const p = listen('a', () => {});
          return () => { void p.then((u) => u()); };
        }, []);
        useEffect(() => {
          let disposed = false;
          let off: (() => void) | undefined;
          void (async () => {
            const fn = await listen<string>('b', () => {});
            if (disposed) { fn(); return; }
            off = fn;
          })();
          return () => { disposed = true; off?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(good, 'Good.tsx')).toEqual([]);
  });

  it('every useEffect calling Tauri listen() across src/ cleans up safely on fast unmount', () => {
    const allViolations: ListenViolation[] = [];
    for (const file of walkSourceFiles(SRC_ROOT)) {
      const code = readFileSync(file, 'utf8');
      if (!code.includes('@tauri-apps/api/event')) continue;
      allViolations.push(...findUnsafeListenEffects(code, relative(SRC_ROOT, file)));
    }
    expect(allViolations).toEqual([]);
  });
});
