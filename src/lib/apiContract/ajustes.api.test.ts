// Contract: the preference, security, data-location and database-backup commands are called
// from api.ts with the argument names their Rust signatures declare (see ./contract.ts), and
// their payloads match the hand-written TypeScript interfaces.
import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  itMatchesRustArguments,
  rustEnumVariants,
  rustStructFields,
  tsInterfaceFields,
  tsStringUnion,
} from './contract';

const REPO_ROOT = path.resolve(__dirname, '../../..');

function readRustStringArray(source: string, constName: string): string[] {
  const re = new RegExp(`const\\s+${constName}\\s*:\\s*&\\[&str\\]\\s*=\\s*&\\[([\\s\\S]*?)\\];`);
  const match = source.match(re);
  if (!match) throw new Error(`could not find ${constName} in commands/preferences.rs`);
  return Array.from(match[1].matchAll(/"([^"]+)"/g), (m) => m[1]);
}

function collectSourceFiles(dir: string, out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      collectSourceFiles(full, out);
    } else if (/\.(ts|tsx)$/.test(entry.name) && !/\.test\.(ts|tsx)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

function collectFrontendPrefKeys(kind: 'write' | 'read'): string[] {
  const files = collectSourceFiles(path.join(REPO_ROOT, 'src'));
  const keys = new Set<string>();
  const callPatterns =
    kind === 'write'
      ? [/\bsetPref\(\s*(['"`])([^'"`]+)\1/g, /\busePersistedPref(?:<[^>]*>)?\(\s*(['"`])([^'"`]+)\1/g]
      : [/\bgetPref\(\s*(['"`])([^'"`]+)\1/g, /\busePersistedPref(?:<[^>]*>)?\(\s*(['"`])([^'"`]+)\1/g];

  for (const file of files) {
    const content = fs.readFileSync(file, 'utf8');
    // Match direct string literals passed to setPref / getPref / usePersistedPref.
    for (const pattern of callPatterns) {
      for (const m of content.matchAll(pattern)) {
        const key = m[2];
        if (!key.includes('${')) keys.add(key);
      }
    }
    // Also resolve single-file `const SOME_PREF = 'key'` constants passed to setPref / getPref.
    const consts = new Map<string, string>();
    for (const m of content.matchAll(/\bconst\s+([A-Z0-9_]+)\s*=\s*(['"])([^'"]+)\2/g)) {
      consts.set(m[1], m[3]);
    }
    const identPattern =
      kind === 'write'
        ? /\b(?:setPref|usePersistedPref(?:<[^>]*>)?)\(\s*([A-Z][A-Z0-9_]+)\b/g
        : /\b(?:getPref|usePersistedPref(?:<[^>]*>)?)\(\s*([A-Z][A-Z0-9_]+)\b/g;
    for (const m of content.matchAll(identPattern)) {
      const resolved = consts.get(m[1]);
      if (resolved) keys.add(resolved);
    }
  }
  return [...keys].sort();
}

describe('api.ts ↔ Rust: preference and security commands', () => {
  itMatchesRustArguments(['preferences.rs', 'security.rs', 'data_location.rs', 'backup.rs', 'system_integration.rs']);

  it('every setPref key called from the frontend is writable in commands/preferences.rs', () => {
    const rust = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri/src/commands/preferences.rs'), 'utf8');
    const writable = new Set(readRustStringArray(rust, 'WRITABLE_PREF_KEYS'));
    const prefixes = readRustStringArray(rust, 'WRITABLE_PREF_PREFIXES');
    const isAllowed = (k: string) => writable.has(k) || prefixes.some((p) => k.startsWith(p) && k.length > p.length);

    const used = collectFrontendPrefKeys('write');
    expect(used.length).toBeGreaterThan(10);
    const rejected = used.filter((k) => !isAllowed(k));
    expect(rejected).toEqual([]);
  });

  it('every getPref key called from the frontend is readable in commands/preferences.rs', () => {
    const rust = fs.readFileSync(path.join(REPO_ROOT, 'src-tauri/src/commands/preferences.rs'), 'utf8');
    const readable = new Set([
      ...readRustStringArray(rust, 'WRITABLE_PREF_KEYS'),
      ...readRustStringArray(rust, 'READ_ONLY_PREF_KEYS'),
    ]);
    const prefixes = readRustStringArray(rust, 'WRITABLE_PREF_PREFIXES');
    const isAllowed = (k: string) => readable.has(k) || prefixes.some((p) => k.startsWith(p) && k.length > p.length);

    const used = collectFrontendPrefKeys('read');
    expect(used.length).toBeGreaterThan(10);
    const rejected = used.filter((k) => !isAllowed(k));
    expect(rejected).toEqual([]);
  });

  it('SystemIntegration has the fields Rust sends', () => {
    expect(rustStructFields('commands/system_integration.rs', 'SystemIntegration')).toEqual(
      tsInterfaceFields('SystemIntegration', 'src/lib/api.ts'),
    );
  });

  it.each(['DataLocationInfo', 'PickedDataFolder', 'DataMoveProgress'])('%s has the fields Rust sends', (name) => {
    expect(rustStructFields('commands/data_location.rs', name)).toEqual(tsInterfaceFields(name, 'src/lib/api.ts'));
  });

  it.each(['BackupStatus', 'BackupCopy'])('%s has the fields Rust sends', (name) => {
    expect(rustStructFields('services/backup/mod.rs', name)).toEqual(tsInterfaceFields(name, 'src/lib/api.ts'));
  });

  it('BackupFrequency has the values Rust accepts', () => {
    expect(tsStringUnion('BackupFrequency', 'src/lib/api.ts')).toEqual(
      rustEnumVariants('services/backup/mod.rs', 'BackupFrequency'),
    );
  });
});
