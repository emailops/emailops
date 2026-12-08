import { listen } from '@tauri-apps/api/event';
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import * as api from '@/lib/api';
import { embeddingRunEnded } from '@/lib/backgroundActivity';
import { errorText } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';
import type { EmailCategory, EmbeddingsConfig } from '@/types';
import { SettingsPanel } from './SettingsPanel';

const ALL_CATEGORIES: EmailCategory[] = ['primary', 'social', 'updates', 'forums', 'promotions'];

const DEFAULT_CONFIG: EmbeddingsConfig = {
  categories: ['primary'],
};

interface AiSearchSettingsProps {
  activeAccountId: string | null;
}

export function AiSearchSettings({ activeAccountId }: AiSearchSettingsProps) {
  const { t } = useTranslation(['common', 'settings']);
  const [config, setConfig] = useState<EmbeddingsConfig>(DEFAULT_CONFIG);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState<string | null>(null);
  const [isRebuilding, setIsRebuilding] = useState(false);
  const [rebuildProgress, setRebuildProgress] = useState<string | null>(null);
  const addLog = useLogStore((s) => s.addLog);

  // Track the embedding rebuild lifecycle so the button reflects backend state
  // even after this dialog is reopened mid-run.
  useEffect(() => {
    const unlisten = listen<{ status: string; message: string }>('embedding-progress', (event) => {
      const { status, message } = event.payload;
      if (status === 'starting' || status === 'clearing' || status === 'generating') {
        setIsRebuilding(true);
        setRebuildProgress(message);
      } else if (embeddingRunEnded(status)) {
        setIsRebuilding(false);
        setRebuildProgress(null);
      }
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    if (!activeAccountId) {
      setLoading(false);
      return;
    }
    let cancelled = false;
    setLoading(true);
    setError(null);
    void (async () => {
      try {
        const cfg = await api.getEmbeddingsConfig(activeAccountId);
        if (!cancelled) setConfig(cfg);
      } catch (e) {
        if (!cancelled) setError(errorText(e));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [activeAccountId]);

  const toggleCategory = (id: EmailCategory) => {
    setConfig((prev) => {
      const has = prev.categories.includes(id);
      return {
        ...prev,
        categories: has ? prev.categories.filter((c) => c !== id) : [...prev.categories, id],
      };
    });
  };

  const handleSave = async () => {
    if (!activeAccountId) return;
    setSaving(true);
    setError(null);
    setSuccess(null);
    try {
      await api.setEmbeddingsConfig(activeAccountId, config);
      setSuccess(t('settings:aiSearch.saved'));
      setTimeout(() => setSuccess(null), 2000);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setSaving(false);
    }
  };

  const handleRebuild = async () => {
    if (!activeAccountId) return;
    setError(null);
    setIsRebuilding(true);
    addLog('info', 'embeddings', t('settings:aiSearch.rebuildLog'));
    try {
      await api.regenerateEmbeddings(activeAccountId);
    } catch (e) {
      setIsRebuilding(false);
      setError(errorText(e));
      addLog('error', 'embeddings', t('settings:aiSearch.rebuildFailLog', { error: errorText(e) }));
    }
  };

  if (!activeAccountId) {
    return <p className="text-gray-500 text-sm p-4">{t('settings:aiSearch.selectAccount')}</p>;
  }
  if (loading) {
    return <p className="text-gray-500 text-sm p-4">{t('common:state.loading')}</p>;
  }

  return (
    <SettingsPanel
      footer={
        <div className="px-6 py-4 border-t border-gray-200 flex justify-end flex-shrink-0">
          <button
            onClick={() => void handleSave()}
            disabled={saving || !activeAccountId}
            className="px-4 py-2 bg-primary-600 text-white rounded text-sm hover:bg-primary-500 disabled:opacity-50"
          >
            {saving ? t('common:state.saving') : t('common:actions.save')}
          </button>
        </div>
      }
    >
      {error && <div className="p-3 bg-red-50 border border-red-200 rounded text-red-700 text-sm">{error}</div>}
      {success && (
        <div className="p-3 bg-green-50 border border-green-200 rounded text-green-700 text-sm">{success}</div>
      )}

      <section>
        <h3 className="text-sm font-semibold text-gray-700 mb-1">{t('settings:aiSearch.categoriesTitle')}</h3>
        <p className="text-xs text-gray-500 mb-3">{t('settings:aiSearch.categoriesHelp')}</p>
        <div className="flex flex-wrap gap-2">
          {ALL_CATEGORIES.map((cat) => {
            const active = config.categories.includes(cat);
            const label =
              cat === 'primary'
                ? t('settings:aiSearch.catPrimary')
                : cat === 'social'
                  ? t('settings:aiSearch.catSocial')
                  : cat === 'updates'
                    ? t('settings:aiSearch.catUpdates')
                    : cat === 'forums'
                      ? t('settings:aiSearch.catForums')
                      : t('settings:aiSearch.catPromotions');
            return (
              <button
                key={cat}
                type="button"
                onClick={() => toggleCategory(cat)}
                className={`px-3 py-1.5 rounded border text-sm transition-colors ${
                  active
                    ? 'bg-primary-700 border-primary-600 text-white'
                    : 'bg-gray-50 border-gray-200 text-gray-500 hover:border-gray-400'
                }`}
              >
                {label}
              </button>
            );
          })}
        </div>
        {config.categories.length === 0 && (
          <p className="text-xs text-amber-600 mt-2">{t('settings:aiSearch.noCategoriesWarn')}</p>
        )}
      </section>

      <section>
        <h3 className="text-sm font-semibold text-gray-700 mb-1">{t('settings:aiSearch.rebuildTitle')}</h3>
        <p className="text-xs text-gray-500 mb-3">{t('settings:aiSearch.rebuildHelp')}</p>
        <button
          type="button"
          onClick={() => void handleRebuild()}
          disabled={isRebuilding || !activeAccountId}
          className="px-3 py-2 rounded border border-gray-300 bg-gray-50 text-sm text-gray-800 hover:border-gray-400 hover:bg-gray-100 disabled:opacity-50 disabled:cursor-not-allowed flex items-center gap-2"
        >
          <svg
            className={`w-4 h-4 ${isRebuilding ? 'animate-spin' : ''}`}
            fill="none"
            stroke="currentColor"
            viewBox="0 0 24 24"
          >
            <path
              strokeLinecap="round"
              strokeLinejoin="round"
              strokeWidth={2}
              d="M4 4v5h.582m15.356 2A8.001 8.001 0 004.582 9m0 0H9m11 11v-5h-.581m0 0a8.003 8.003 0 01-15.357-2m15.357 2H15"
            />
          </svg>
          {isRebuilding ? t('settings:aiSearch.rebuilding') : t('settings:aiSearch.rebuildButton')}
        </button>
        {rebuildProgress && <p className="text-xs text-gray-500 mt-2">{rebuildProgress}</p>}
      </section>
    </SettingsPanel>
  );
}
