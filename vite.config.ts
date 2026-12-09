/// <reference types="vitest" />

import react from '@vitejs/plugin-react';
import path from 'path';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      '@': path.resolve(import.meta.dirname, './src'),
    },
  },
  test: {
    environment: 'jsdom',
    // Keep per-file isolation while reusing the jsdom environment once per
    // worker instead of constructing it from scratch for every test file
    // (~69% of CI frontend test time was pure jsdom boot overhead).
    // Use `vmForks` (not `vmThreads`) because Node worker_threads ignore
    // runtime `process.env.TZ` updates (`vi.stubEnv('TZ', ...)` in DST tests
    // such as snooze.test.ts on UTC CI runners).
    pool: 'vmForks',
    globals: true,
    // Never pick up test files from agent worktrees under .claude/ — they
    // duplicate src/ against a different node_modules (two React copies →
    // null-hooks errors) and would fail main's suite spuriously. `.tasks/` is
    // the private task-board repo some checkouts clone in place; its plugin
    // tests need the Claude Code runtime, not the app's.
    exclude: ['**/node_modules/**', '**/dist/**', '.claude/**', '.tasks/**'],
    // Only read by `vitest run --coverage` (make coverage-ts); the plain gate
    // run does not collect coverage. Reports land in the gitignored
    // src-tauri/reports/ tree next to the Rust coverage.
    coverage: {
      provider: 'v8',
      include: ['src/**/*.{ts,tsx}'],
      exclude: ['src/**/*.test.{ts,tsx}', 'src/**/*.d.ts', 'src/types/**', 'src/main.tsx'],
      reporter: ['text-summary', 'html', 'json-summary', 'json'],
      reportsDirectory: 'src-tauri/reports/coverage/ts',
    },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: {
      // .claude/worktrees/ holds full checkouts; edits or an `npm ci` there
      // would otherwise reload (or end) a `make dev` run from this checkout.
      ignored: ['**/src-tauri/**', '**/.claude/**'],
    },
  },
});
