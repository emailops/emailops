// The label a Lens column shows: built-in template columns in the UI
// language, every other column as the user wrote it.

import { useCallback, useMemo } from 'react';
import { useTranslation } from 'react-i18next';

import type { LensColumn } from '@/types';

// Column keys used by the built-in Lens templates (src-tauri/.../templates.rs).
// Their headers are localized at display time via `lenses:columns.builtin.*`.
// User-defined columns (and built-in columns the user has renamed) fall back
// to the label stored on the Lens.
const BUILTIN_COLUMN_KEYS = [
  'amount',
  'by_when',
  'cadence',
  'cancel_url',
  'client',
  'company',
  'confidence',
  'confirmation_code',
  'contact_email',
  'contact_name',
  'currency',
  'days_overdue',
  'days_silent',
  'destination',
  'due_date',
  'end_date',
  'invoice_number',
  'newsletter',
  'next_renewal',
  'paid',
  'phone',
  'priority_guess',
  'promise',
  'provider',
  'question_summary',
  'received_date',
  'recipient',
  'reference',
  'request_type',
  'sender_name',
  'sent_date',
  'service',
  'start_date',
  'status',
  'subject',
  'summary',
  'top_topic',
  'transfer_id',
  'travel_type',
  'vendor',
  'worth_clicking',
] as const;

type BuiltinColumnKey = (typeof BUILTIN_COLUMN_KEYS)[number];

function isBuiltinColumnKey(key: string): key is BuiltinColumnKey {
  return (BUILTIN_COLUMN_KEYS as readonly string[]).includes(key);
}

/** A Lens column's label in the UI language. A built-in column is translated
 *  only while its stored label is still the English default: if the user
 *  renamed it, their label stays. */
export function useColumnLabel(): (c: LensColumn) => string {
  const { t, i18n } = useTranslation(['lenses']);
  const enT = useMemo(() => i18n.getFixedT('en', 'lenses'), [i18n]);
  return useCallback(
    (c: LensColumn): string => {
      if (isBuiltinColumnKey(c.key) && enT(`columns.builtin.${c.key}`) === c.label) {
        return t(`lenses:columns.builtin.${c.key}`);
      }
      return c.label;
    },
    [t, enT],
  );
}
