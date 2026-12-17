import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const ENGLISH: Record<string, string> = { 'columns.builtin.amount': 'Amount' };
vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string) => `es:${key}`,
    i18n: { language: 'es', getFixedT: () => (key: string) => ENGLISH[key] ?? key },
  }),
}));

import type { LensColumn } from '@/types';
import { useColumnLabel } from './useColumnLabel';

const column = (key: string, label: string): LensColumn => ({
  key,
  label,
  type: 'currency',
  description: '',
  required: false,
});

let container: HTMLDivElement;
let root: Root;
let label: (c: LensColumn) => string = () => '';

function Probe() {
  label = useColumnLabel();
  return null;
}

beforeEach(async () => {
  container = document.createElement('div');
  root = createRoot(container);
  await act(async () => root.render(<Probe />));
});

afterEach(() => act(() => root.unmount()));

describe('useColumnLabel', () => {
  it('translates a built-in column that keeps its English label', () => {
    expect(label(column('amount', 'Amount'))).toBe('es:lenses:columns.builtin.amount');
  });

  it('keeps the label of a built-in column the user renamed', () => {
    expect(label(column('amount', 'Total paid'))).toBe('Total paid');
  });

  it('keeps the label of a column the user added', () => {
    expect(label(column('my_amount', 'Amount'))).toBe('Amount');
  });
});
