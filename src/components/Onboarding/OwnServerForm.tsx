import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ServerDisclosureDialog } from '@/components/Settings/AiSettings/ServerDisclosureDialog';
import { embeddingModelForSource, LoadedModels } from '@/components/Settings/AiSettings/ServerPanel';
import { disclosureHost } from '@/components/Settings/AiSettings/serverSettings';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { useAiStore } from '@/stores/aiStore';
import { useLogStore } from '@/stores/logStore';
import type { CatalogModel } from '@/types';

/** Local servers people usually run, at their OpenAI-compatible `/v1` path. */
const PRESETS = [
  { key: 'presetOllama', url: 'http://localhost:11434/v1' },
  { key: 'presetLmStudio', url: 'http://localhost:1234/v1' },
] as const;

const INPUT_CLASS =
  'w-full bg-white text-gray-900 border border-gray-300 rounded px-3 py-2 text-sm focus:border-primary-500 outline-none font-mono';

interface OwnServerFormProps {
  catalog: CatalogModel[];
  /** Whether the in-app runtime runs here; `null` when the probe failed. */
  embeddedAvailable: boolean | null;
  /** The remote host whose disclosure was already confirmed, if any. */
  disclosedHost: string | null;
  onFinish: () => void;
  /** Back to the in-app AI card. */
  onUseAppAi: () => void;
}

/**
 * "My own server" in the first-run wizard: a server the user runs (Ollama,
 * LM Studio, another) saved as Settings → AI's OpenAI-compatible provider.
 * The email index is computed in the app when its runtime runs here, so mail
 * goes to the server for chat only; otherwise the server computes it too.
 */
export function OwnServerForm({ catalog, embeddedAvailable, disclosedHost, onFinish, onUseAppAi }: OwnServerFormProps) {
  const { t } = useTranslation(['auth', 'settings']);
  const addLog = useLogStore((s) => s.addLog);
  const [baseUrl, setBaseUrl] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [model, setModel] = useState('');
  const [models, setModels] = useState<string[]>([]);
  const [connecting, setConnecting] = useState(false);
  const [connectError, setConnectError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  // The remote host waiting for the disclosure before the save goes on.
  const [pendingHost, setPendingHost] = useState<string | null>(null);

  const connect = async () => {
    setConnecting(true);
    setConnectError(null);
    try {
      const typed = baseUrl.trim();
      const listed = await api.listOpenAiCompatibleModels(typed, apiKey.trim() || null);
      setModels(listed.models.map((m) => m.id));
      // The API may only answer under `/v1`: keep the URL that answered.
      if (listed.baseUrl !== typed) setBaseUrl(listed.baseUrl);
    } catch (err) {
      const message = errorText(err);
      setConnectError(message);
      addLog('error', 'ai', `Own server did not answer: ${message}`);
    } finally {
      setConnecting(false);
    }
  };

  const save = async (acceptedHost: string | null) => {
    setSaving(true);
    setSaveError(null);
    const source = embeddedAvailable ? 'inapp' : 'server';
    try {
      await api.setAiConfig(
        'openai_compatible',
        model.trim(),
        embeddingModelForSource(source, catalog),
        null,
        0,
        false,
        undefined,
        {
          baseUrl: baseUrl.trim(),
          apiKey: apiKey.trim() || null,
          clearApiKey: false,
          embeddingSource: source,
          contextWindow: 0,
          disclosureAcceptedHost: acceptedHost,
        },
      );
      await useAiStore.getState().setEnabled(true);
      addLog('success', 'ai', 'AI backend set to an own server');
      onFinish();
    } catch (err) {
      const message = errorText(err);
      setSaveError(message);
      addLog('error', 'ai', `Failed to save the own server: ${message}`);
    } finally {
      setSaving(false);
    }
  };

  const requestSave = () => {
    const host = disclosureHost(baseUrl, disclosedHost);
    if (host) setPendingHost(host);
    else void save(null);
  };

  const canSave = baseUrl.trim() !== '' && model.trim() !== '' && !saving;

  return (
    <div className="space-y-3">
      {(connectError || saveError) && (
        <div role="alert" className="p-3 bg-red-50 border border-red-200 rounded text-red-700 text-sm space-y-2">
          <p>
            {connectError
              ? t('auth:onboarding.ownServer.connectFailed', { error: connectError })
              : t('auth:onboarding.ownServer.saveFailed', { error: saveError ?? '' })}
          </p>
          {connectError && (
            <div className="flex flex-wrap gap-2">
              <ExitButton label={t('auth:onboarding.ownServer.retry')} onClick={() => void connect()} />
              <ExitButton label={t('auth:onboarding.ownServer.useAppAi')} onClick={onUseAppAi} />
              <ExitButton label={t('auth:onboarding.ownServer.continueWithoutAi')} onClick={onFinish} />
            </div>
          )}
        </div>
      )}

      <p className="text-xs text-gray-500">{t('auth:onboarding.ownServer.intro')}</p>

      <div>
        <div className="flex items-center gap-2 mb-1">
          <span className="text-xs font-medium text-gray-700">{t('auth:onboarding.ownServer.url')}</span>
          {PRESETS.map((p) => (
            <button
              key={p.key}
              type="button"
              onClick={() => setBaseUrl(p.url)}
              className="px-2 py-0.5 text-[11px] text-gray-700 border border-gray-300 rounded hover:bg-gray-100"
            >
              {t(`auth:onboarding.ownServer.${p.key}`)}
            </button>
          ))}
        </div>
        <input
          type="text"
          data-testid="own-server-url"
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
          placeholder={PRESETS[1].url}
          aria-label={t('auth:onboarding.ownServer.url')}
          className={INPUT_CLASS}
        />
      </div>

      <div>
        <label className="block text-xs font-medium text-gray-700 mb-1">
          {t('auth:onboarding.ownServer.apiKey')}
          <input
            type="password"
            value={apiKey}
            onChange={(e) => setApiKey(e.target.value)}
            className={`${INPUT_CLASS} mt-1`}
          />
        </label>
      </div>

      <button
        type="button"
        onClick={() => void connect()}
        disabled={connecting || baseUrl.trim() === ''}
        className="px-3 py-1.5 text-xs bg-gray-100 hover:bg-gray-200 text-gray-800 rounded disabled:opacity-50 disabled:cursor-not-allowed"
      >
        {connecting ? t('auth:onboarding.ownServer.connecting') : t('auth:onboarding.ownServer.connect')}
      </button>

      <div>
        <label className="block text-xs font-medium text-gray-700 mb-1">
          {t('auth:onboarding.ownServer.model')}
          <input
            type="text"
            data-testid="own-server-model"
            value={model}
            onChange={(e) => setModel(e.target.value)}
            className={`${INPUT_CLASS} mt-1`}
          />
        </label>
        <LoadedModels
          testId="own-server-models"
          label={t('auth:onboarding.ownServer.model')}
          models={models}
          selected={model}
          onPick={setModel}
        />
      </div>

      <div className="flex justify-end">
        <button
          type="button"
          onClick={requestSave}
          disabled={!canSave}
          className="px-5 py-2 bg-primary-600 text-white rounded text-sm hover:bg-primary-500 disabled:opacity-50 disabled:cursor-not-allowed"
        >
          {saving ? t('auth:onboarding.aiBackend.saving') : t('auth:onboarding.ownServer.saveAndStart')}
        </button>
      </div>

      {pendingHost && (
        <ServerDisclosureDialog
          host={pendingHost}
          onCancel={() => setPendingHost(null)}
          onConfirm={() => {
            const host = pendingHost;
            setPendingHost(null);
            void save(host);
          }}
        />
      )}
    </div>
  );
}

function ExitButton({ label, onClick }: { label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="px-2 py-1 text-xs font-medium bg-white border border-red-200 rounded hover:bg-red-100"
    >
      {label}
    </button>
  );
}
