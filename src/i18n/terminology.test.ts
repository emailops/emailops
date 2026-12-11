// Terms that stay in English in every locale (`src/CLAUDE.md`), and the
// reasoning-trace labels that stay English in Spanish and Chinese. Contributors
// translate from the English file and never read agent docs, so the rule lives
// here as well.

import { describe, expect, it } from 'vitest';

import { NAMESPACES, resources, SUPPORTED_LANGUAGES } from './resources';

/** Every `[path, value]` leaf of a translations tree. */
function leaves(node: unknown, prefix = ''): [string, string][] {
  if (typeof node === 'string') return [[prefix, node]];
  if (node === null || typeof node !== 'object') return [];
  return Object.entries(node as Record<string, unknown>).flatMap(([k, v]) => leaves(v, prefix ? `${prefix}.${k}` : k));
}

function lookup(tree: unknown, path: string): unknown {
  return path
    .split('.')
    .reduce<unknown>(
      (acc, k) => (acc && typeof acc === 'object' ? (acc as Record<string, unknown>)[k] : undefined),
      tree,
    );
}

const translated = SUPPORTED_LANGUAGES.filter((l) => l !== 'en');

describe.each(translated)('%s keeps the English-only terms', (lang) => {
  it.each([...NAMESPACES])('%s', (ns) => {
    const en = resources.en[ns as keyof typeof resources.en];
    const ours = resources[lang][ns as keyof typeof resources.en];
    const broken = leaves(en).flatMap(([path, value]) => {
      const other = lookup(ours, path);
      if (typeof other !== 'string') return [];
      const missing = [];
      if (/embedding/i.test(value) && !/embedding/i.test(other)) missing.push('Embedding');
      if (/\bLogs\b/.test(value) && !other.includes('Logs')) missing.push('Logs');
      return missing.map((term) => `${path}: "${term}" → ${other}`);
    });
    expect(broken).toEqual([]);
  });
});

describe('reasoning-trace labels', () => {
  it.each(['es', 'zh'] as const)('stay English in %s', (lang) => {
    expect(resources[lang].chat.reasoning.trace.tool).toBe('tool:');
    expect(resources[lang].chat.reasoning.flow.kind.tool).toBe('tool_call:');
  });
});
