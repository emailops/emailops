// Guard against Tauri `listen()` leaks when a component unmounts before the
// asynchronous `listen()` Promise resolves (v0.7.0 audit FE-03).
//
// Safe patterns inside `useEffect` / `useLayoutEffect`:
//   1. Store the Promise returned by `listen(...)` and clean up with
//      `return () => { void p.then((u) => u()); }` (or iterate an array of promises).
//   2. Track a cancellation flag (`disposed` / `cancelled` / `active` / `mounted`),
//      set it in the cleanup function, AND explicitly branch on it AFTER `await listen(...)`
//      or inside `listen(...).then(...)` to invoke the resolved unlisten handle immediately.
//
// Unsafe patterns caught by this guard:
//   - `await listen(...)` without checking the cancellation flag after the `await`
//   - `listen(...).then(fn => { unlisten = fn })` without checking the flag inside `.then`
//   - `listen(...)` inside an effect without a cleanup return

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';

const SRC_ROOT = join(__dirname, '..');
const FLAG_IDENT = '(?:disposed|cancelled|canceled|isMounted|mounted|active|aborted)';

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

/** Extract every `useEffect` and `useLayoutEffect` callback body (arrow or function expr). */
function extractEffectBodies(code: string): Array<{ line: number; body: string }> {
  const results: Array<{ line: number; body: string }> = [];
  const re = /\b(?:useEffect|useLayoutEffect)\s*\(/g;
  for (;;) {
    const m = re.exec(code);
    if (!m) break;
    const callStart = m.index;
    const parenOpen = code.indexOf('(', callStart);
    const parenClose = findMatching(code, parenOpen, '(', ')');
    if (parenClose < 0) continue;

    // Locate callback body `{ ... }` for either `() => {` or `function (...) {`.
    const inside = code.slice(parenOpen + 1, parenClose);
    const arrowRel = inside.indexOf('=>');
    const fnRel = inside.search(/\bfunction\b/);
    let bodySearchFrom = -1;
    if (arrowRel >= 0 && (fnRel < 0 || arrowRel < fnRel)) {
      bodySearchFrom = parenOpen + 1 + arrowRel + 2;
    } else if (fnRel >= 0) {
      const fnParen = code.indexOf('(', parenOpen + 1 + fnRel);
      if (fnParen >= 0 && fnParen < parenClose) {
        const fnParenClose = findMatching(code, fnParen, '(', ')');
        if (fnParenClose >= 0 && fnParenClose < parenClose) {
          bodySearchFrom = fnParenClose + 1;
        }
      }
    }
    if (bodySearchFrom < 0) continue;

    const braceOpen = code.indexOf('{', bodySearchFrom);
    if (braceOpen < 0 || braceOpen > parenClose) continue;
    const braceClose = findMatching(code, braceOpen, '{', '}');
    if (braceClose < 0 || braceClose > parenClose) continue;

    const line = code.slice(0, callStart).split('\n').length;
    results.push({ line, body: code.slice(braceOpen + 1, braceClose) });
  }
  return results;
}

/** Extract top-level `return () => ...` cleanup snippets from an effect body. */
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

/** Extract an `if (...) <stmt-or-block> [else <stmt-or-block>]` snippet starting at `ifIdx`. */
function extractIfStatement(code: string, ifIdx: number): string {
  const condOpen = code.indexOf('(', ifIdx);
  if (condOpen < 0) return '';
  const condClose = findMatching(code, condOpen, '(', ')');
  if (condClose < 0) return '';

  const consumeBranch = (start: number): number => {
    let i = start;
    while (i < code.length && /\s/.test(code[i])) i++;
    if (i >= code.length) return i;
    if (code[i] === '{') {
      const end = findMatching(code, i, '{', '}');
      return end >= 0 ? end + 1 : code.length;
    }
    const semi = code.indexOf(';', i);
    return semi >= 0 ? semi + 1 : code.length;
  };

  let end = consumeBranch(condClose + 1);
  const rest = code.slice(end).trimStart();
  if (/^else\b/.test(rest)) {
    const elseStart = code.indexOf('else', end) + 4;
    end = consumeBranch(elseStart);
  }
  return code.slice(ifIdx, end);
}

/** Verify that after every `await listen(...)` call, the code explicitly branches on a
 *  cancellation flag AND invokes the resolved unlisten handle on the cancelled path. */
function everyAwaitListenChecksFlagAfter(body: string): boolean {
  const re = /\bawait\s+listen(?:\s*<[^>]+>)?\s*\(/g;
  const flagBranchRe = new RegExp(`\\bif\\s*\\(\\s*!?\\s*${FLAG_IDENT}\\b`);
  let matchedAny = false;
  for (;;) {
    const m = re.exec(body);
    if (!m) break;
    matchedAny = true;
    const parenOpen = body.indexOf('(', m.index);
    const parenClose = findMatching(body, parenOpen, '(', ')');
    if (parenClose < 0) return false;

    // Extract handle variable assigned from `await listen(...)`, if any.
    const before = body.slice(Math.max(0, m.index - 80), m.index);
    const lhsMatch = before.match(/([A-Za-z_$][A-Za-z0-9_$]*)\s*=\s*$/);
    const handleVar = lhsMatch?.[1];

    // Inspect the statements immediately following this awaited listen() (up to 320 chars).
    const afterAwait = body.slice(parenClose + 1, parenClose + 320);
    const branchMatch = flagBranchRe.exec(afterAwait);
    if (!branchMatch) {
      return false;
    }
    const ifStmt = extractIfStatement(body, parenClose + 1 + branchMatch.index);
    if (handleVar) {
      const callsHandle = new RegExp(`\\b${handleVar}\\s*(?:\\?\\.)?\\s*\\(`).test(ifStmt);
      if (!callsHandle) {
        return false;
      }
    }
  }
  return matchedAny;
}

/** Verify that every `.then(...)` callback attached to a listen Promise in the setup body
 *  checks a cancellation flag AND invokes the resolved unlisten parameter on cancellation. */
function everySetupThenChecksFlagAndUnlistens(setupBody: string): boolean {
  const re = /\.then\s*\(/g;
  const flagBranchRe = new RegExp(`\\bif\\s*\\(\\s*!?\\s*${FLAG_IDENT}\\b`);
  let matchedAny = false;
  for (;;) {
    const m = re.exec(setupBody);
    if (!m) break;
    matchedAny = true;
    const thenOpen = setupBody.indexOf('(', m.index);
    const thenClose = findMatching(setupBody, thenOpen, '(', ')');
    if (thenClose < 0) return false;
    const thenBlock = setupBody.slice(thenOpen + 1, thenClose);
    const branchMatch = flagBranchRe.exec(thenBlock);
    if (!branchMatch) {
      return false;
    }
    const paramMatch = thenBlock.match(
      /^\s*(?:async\s+)?(?:\(\s*([A-Za-z_$][A-Za-z0-9_$]*)|([A-Za-z_$][A-Za-z0-9_$]*)\s*=>|function\s*\(\s*([A-Za-z_$][A-Za-z0-9_$]*))/,
    );
    const paramName = paramMatch?.[1] ?? paramMatch?.[2] ?? paramMatch?.[3];
    if (paramName) {
      const ifStmt = extractIfStatement(thenBlock, branchMatch.index);
      const callsParam = new RegExp(`\\b${paramName}\\s*(?:\\?\\.)?\\s*\\(`).test(ifStmt);
      if (!callsParam) {
        return false;
      }
    }
  }
  return matchedAny;
}

function findUnsafeListenEffects(rawCode: string, relPath: string): ListenViolation[] {
  const code = stripComments(rawCode);
  if (!importsTauriListen(code)) return [];

  const violations: ListenViolation[] = [];
  for (const { line, body } of extractEffectBodies(code)) {
    if (!/\blisten(?:\s*<[^>]+>)?\s*\(/.test(body)) continue;

    const cleanup = extractCleanupReturns(body);
    const setupBody = cleanup ? body.replace(cleanup.trim(), '') : body;
    const hasAwaitedListen = /\bawait\s+listen(?:\s*<[^>]+>)?\s*\(/.test(setupBody);
    const hasSetupThen = /\.then\s*\(/.test(setupBody);
    const cleanupChainsThen = /\.then\s*\(/.test(cleanup);
    const cleanupSetsFlag = new RegExp(`\\b${FLAG_IDENT}\\s*=`).test(cleanup);

    if (!cleanup.trim()) {
      violations.push({
        file: relPath,
        line,
        reason: 'effect calls listen() without returning a cleanup function',
      });
    } else if (hasAwaitedListen) {
      if (!cleanupSetsFlag || !everyAwaitListenChecksFlagAfter(setupBody)) {
        violations.push({
          file: relPath,
          line,
          reason:
            'effect awaits listen() without checking a cancellation flag and calling the unlisten handle immediately after await',
        });
      }
    } else if (hasSetupThen && !cleanupChainsThen) {
      if (!cleanupSetsFlag || !everySetupThenChecksFlagAndUnlistens(setupBody)) {
        violations.push({
          file: relPath,
          line,
          reason:
            'effect attaches .then(...) to a listen() Promise without checking a cancellation flag and calling the unlisten handle inside .then()',
        });
      }
    } else if (!cleanupChainsThen && !cleanupSetsFlag) {
      violations.push({
        file: relPath,
        line,
        reason: 'effect cleanup neither chains .then() on the listen Promise nor sets a cancellation flag',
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

  it('flags awaited listen() even when a disposed variable exists but is not checked after await', () => {
    const bypass = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function Bypass() {
        useEffect(() => {
          let disposed = false;
          let unlisten: (() => void) | undefined;
          void (async () => {
            unlisten = await listen('foo', () => {});
          })();
          return () => { disposed = true; unlisten?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(bypass, 'Bypass.tsx')).toHaveLength(1);
  });

  it('flags awaited listen() that checks the flag but returns without calling the unlisten handle', () => {
    const leaky = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function LeakyReturn() {
        useEffect(() => {
          let active = true;
          let unlisten: (() => void) | undefined;
          void (async () => {
            const u = await listen('foo', () => {});
            if (!active) return;
            unlisten = u;
          })();
          return () => { active = false; unlisten?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(leaky, 'LeakyReturn.tsx')).toHaveLength(1);
  });

  it('flags listen() stored in a variable with an unguarded p.then(...) assignment', () => {
    const leaky = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function LeakyVarThen() {
        useEffect(() => {
          let disposed = false;
          let unlisten: (() => void) | undefined;
          const p = listen('foo', () => {});
          void p.then((u) => { unlisten = u; });
          return () => { disposed = true; unlisten?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(leaky, 'LeakyVarThen.tsx')).toHaveLength(1);
  });

  it('flags listen().then() that assigns unlisten without checking the flag inside .then()', () => {
    const buggy = `
      import { useEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function BadThen() {
        useEffect(() => {
          let disposed = false;
          let unlisten: (() => void) | undefined;
          void listen('foo', () => {}).then((fn) => { unlisten = fn; });
          return () => { disposed = true; unlisten?.(); };
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(buggy, 'BadThen.tsx')).toHaveLength(1);
  });

  it('flags unsafe listen() inside useLayoutEffect and function() callbacks', () => {
    const buggy = `
      import { useLayoutEffect } from 'react';
      import { listen } from '@tauri-apps/api/event';
      export function BadLayout() {
        useLayoutEffect(function () {
          void listen('foo', () => {});
        }, []);
        return null;
      }
    `;
    expect(findUnsafeListenEffects(buggy, 'BadLayout.tsx')).toHaveLength(1);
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

  it('every useEffect / useLayoutEffect calling Tauri listen() across src/ cleans up safely on fast unmount', () => {
    const allViolations: ListenViolation[] = [];
    for (const file of walkSourceFiles(SRC_ROOT)) {
      const code = readFileSync(file, 'utf8');
      if (!code.includes('@tauri-apps/api/event')) continue;
      allViolations.push(...findUnsafeListenEffects(code, relative(SRC_ROOT, file)));
    }
    expect(allViolations).toEqual([]);
  });

  it('every store module importing Tauri listen() either guards singleton registration or returns/stores the unlisten handle', () => {
    const storesRoot = join(SRC_ROOT, 'stores');
    const offenders: string[] = [];
    for (const file of walkSourceFiles(storesRoot)) {
      const raw = readFileSync(file, 'utf8');
      const code = stripComments(raw);
      if (!importsTauriListen(code)) continue;
      const hasSingletonGuard = /\bif\s*\(\s*(?:listenersStarted|unlistenFn|initialized)\s*\)\s*return\b/.test(code);
      const returnsUnlisten = /\breturn\s+unlisten\b/.test(code);
      const isTopLevelModuleSubscription = /^(?:void\s+)?listen(?:\s*<[^>]+>)?\s*\(/m.test(code);
      if (!hasSingletonGuard && !returnsUnlisten && !isTopLevelModuleSubscription) {
        offenders.push(relative(SRC_ROOT, file));
      }
    }
    expect(offenders).toEqual([]);
  });
});
