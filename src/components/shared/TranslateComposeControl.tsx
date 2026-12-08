import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { ComposeTranslatedEvent, TranslationFailedEvent } from '@/lib/api';
import * as api from '@/lib/api';
import { htmlToPlainText, plainTextToHtml } from '@/lib/composeHtml';
import { errorText } from '@/lib/errors';
import { languageDisplayName } from '@/lib/language';
import { useAiStore } from '@/stores/aiStore';
import { useTranslationEnabledStore } from '@/stores/featureToggleStore';

/** Free-text target cap; mirrors `MAX_TARGET_LANGUAGE_CHARS` on the backend. */
const MAX_TARGET_CHARS = 40;

interface TranslateComposeControlProps {
  /** Current editor HTML — read at click time, applied back via `onApply`. */
  bodyHtml: string;
  onApply: (html: string) => void;
  /** ISO code of a fixed target (reply-in-thread-language mode). When absent
   *  the control opens a free-text target input (new compose). */
  fixedTargetCode?: string;
  disabled?: boolean;
}

/**
 * "Translate to …" button for the compose surfaces. Translation is a
 * plain-text roundtrip (Tiptap HTML → text → model → `plainTextToHtml`), so
 * rich formatting is flattened — "Undo translation" restores the exact
 * pre-translation HTML.
 */
export function TranslateComposeControl({
  bodyHtml,
  onApply,
  fixedTargetCode,
  disabled,
}: TranslateComposeControlProps) {
  const { t, i18n } = useTranslation(['compose']);
  const { enabled: aiEnabled } = useAiStore();
  const { enabled: translationEnabled } = useTranslationEnabledStore();
  const [isTranslating, setIsTranslating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [undoHtml, setUndoHtml] = useState<string | null>(null);
  const [showInput, setShowInput] = useState(false);
  const [target, setTarget] = useState('');
  const requestIdRef = useRef<string | null>(null);
  const awaitingRequestIdRef = useRef(false);
  const earlyOutcomesRef = useRef(
    new Map<
      string,
      { kind: 'translated'; event: ComposeTranslatedEvent } | { kind: 'failed'; event: TranslationFailedEvent }
    >(),
  );
  const targetInputRef = useRef<HTMLInputElement>(null);
  // The parent re-creates `onApply` per render; the long-lived listener below
  // must call the latest one, not the closure it mounted with.
  const onApplyRef = useRef(onApply);
  onApplyRef.current = onApply;

  // Focus the target input when it appears (a11y-friendly alternative to
  // `autoFocus`: only fires in response to the user's explicit click).
  useEffect(() => {
    if (showInput) targetInputRef.current?.focus();
  }, [showInput]);

  useEffect(() => {
    let disposed = false;
    let unTranslated: UnlistenFn | undefined;
    let unFailed: UnlistenFn | undefined;
    void (async () => {
      try {
        const fnTranslated = await listen<ComposeTranslatedEvent>('compose-translated', (event) => {
          if (awaitingRequestIdRef.current && requestIdRef.current === null) {
            earlyOutcomesRef.current.set(event.payload.requestId, { kind: 'translated', event: event.payload });
            return;
          }
          if (event.payload.requestId !== requestIdRef.current) return;
          requestIdRef.current = null;
          setIsTranslating(false);
          setShowInput(false);
          onApplyRef.current(plainTextToHtml(event.payload.text));
        });
        if (disposed) {
          fnTranslated();
          return;
        }
        unTranslated = fnTranslated;

        const fnFailed = await listen<TranslationFailedEvent>('translation-failed', (event) => {
          if (awaitingRequestIdRef.current && requestIdRef.current === null) {
            earlyOutcomesRef.current.set(event.payload.requestId, { kind: 'failed', event: event.payload });
            return;
          }
          if (event.payload.requestId !== requestIdRef.current) return;
          requestIdRef.current = null;
          setIsTranslating(false);
          setUndoHtml(null);
          setError(event.payload.error);
        });
        if (disposed) {
          fnFailed();
          return;
        }
        unFailed = fnFailed;
      } catch (err) {
        if (!disposed) setError(errorText(err));
      }
    })();
    return () => {
      disposed = true;
      unTranslated?.();
      unFailed?.();
    };
  }, []);

  if (!aiEnabled || !translationEnabled) return null;

  const start = async (targetValue: string) => {
    const trimmed = targetValue.trim();
    const plain = htmlToPlainText(bodyHtml);
    if (!trimmed || !plain.trim() || isTranslating) return;
    setError(null);
    setUndoHtml(bodyHtml);
    setIsTranslating(true);
    requestIdRef.current = null;
    earlyOutcomesRef.current.clear();
    awaitingRequestIdRef.current = true;
    try {
      const requestId = await api.translateComposeText(plain, trimmed);
      awaitingRequestIdRef.current = false;
      const early = earlyOutcomesRef.current.get(requestId);
      earlyOutcomesRef.current.clear();
      if (early) {
        setIsTranslating(false);
        if (early.kind === 'translated') {
          setShowInput(false);
          onApplyRef.current(plainTextToHtml(early.event.text));
        } else {
          setUndoHtml(null);
          setError(early.event.error);
        }
      } else {
        requestIdRef.current = requestId;
      }
    } catch (err) {
      awaitingRequestIdRef.current = false;
      earlyOutcomesRef.current.clear();
      requestIdRef.current = null;
      setIsTranslating(false);
      setUndoHtml(null);
      setError(errorText(err));
    }
  };

  const undo = () => {
    if (undoHtml === null) return;
    onApply(undoHtml);
    setUndoHtml(null);
  };

  const hasBody = htmlToPlainText(bodyHtml).trim().length > 0;
  const buttonDisabled = disabled || isTranslating || !hasBody;
  const buttonClass =
    'inline-flex items-center gap-1.5 px-3 py-2 text-sm font-medium text-primary-700 bg-primary-50 border border-primary-200 rounded-lg hover:bg-primary-100 disabled:cursor-not-allowed disabled:opacity-50';

  return (
    <div className="flex items-center gap-2 min-w-0">
      {fixedTargetCode ? (
        <button
          type="button"
          onClick={() => void start(fixedTargetCode)}
          disabled={buttonDisabled}
          className={buttonClass}
        >
          {isTranslating && <div className="h-3 w-3 animate-spin rounded-full border-b-2 border-primary-600" />}
          {isTranslating
            ? t('compose:translate.translating')
            : t('compose:translate.toLanguage', {
                language: languageDisplayName(fixedTargetCode, i18n.language),
              })}
        </button>
      ) : showInput ? (
        <form
          className="flex items-center gap-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            void start(target);
          }}
        >
          <input
            ref={targetInputRef}
            type="text"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            maxLength={MAX_TARGET_CHARS}
            placeholder={t('compose:translate.placeholder')}
            className="w-44 text-sm border border-gray-300 rounded-lg px-2.5 py-1.5 bg-white focus:border-primary-500 outline-none"
            onKeyDown={(e) => {
              if (e.key === 'Escape') setShowInput(false);
            }}
          />
          <button type="submit" disabled={isTranslating || !target.trim()} className={buttonClass}>
            {isTranslating && <div className="h-3 w-3 animate-spin rounded-full border-b-2 border-primary-600" />}
            {isTranslating ? t('compose:translate.translating') : t('compose:translate.apply')}
          </button>
        </form>
      ) : (
        <button type="button" onClick={() => setShowInput(true)} disabled={buttonDisabled} className={buttonClass}>
          {t('compose:translate.open')}
        </button>
      )}
      {undoHtml !== null && !isTranslating && (
        <button
          type="button"
          onClick={undo}
          className="text-xs font-medium text-gray-500 hover:text-gray-700 whitespace-nowrap"
        >
          {t('compose:translate.undo')}
        </button>
      )}
      {error && (
        <span className="text-xs text-red-600 truncate" title={error}>
          {t('compose:translate.failed', { error })}
        </span>
      )}
    </div>
  );
}
