import { listen } from '@tauri-apps/api/event';
import { open as openFileDialog } from '@tauri-apps/plugin-dialog';
import { open as openExternal } from '@tauri-apps/plugin-shell';
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { DEFAULT_OPENROUTER_CHAT_MODEL } from '@/components/Settings/AiSettings/helpers';
import { RECOMMENDED_OPENROUTER_EMBEDDING_MODELS } from '@/components/Settings/AiSettings/openRouterEmbeddingModels';
import { recommendedEmbeddingOptions } from '@/components/Settings/AiSettings/openRouterEmbeddingOptions';
import { Select } from '@/components/shared/Select';
import * as api from '@/lib/api';
import { getSafeExternalUrl } from '@/lib/emailFormatting';
import { errorText, isDataPolicyError } from '@/lib/errors';
import { primaryAction } from '@/lib/onboarding';
import { credentialStoreKey } from '@/lib/platform';
import { useAiStore } from '@/stores/aiStore';
import { useLogStore } from '@/stores/logStore';
import type { CatalogModel, ModelDownloadProgress } from '@/types';
import { OwnServerForm } from './OwnServerForm';

const HUGGINGFACE_URL = 'https://huggingface.co';

/** Selector value of the entry that reveals the free-text model id field. */
const OTHER_EMBEDDING_MODEL = '__other__';

type Backend = 'llamacpp' | 'ownServer' | 'openrouter';

/**
 * The wizard's last step: which engine answers. Its primary button ends the
 * wizard without waiting for the chat model — for the in-app runtime it
 * starts the download when the model is not on disk, saves the config and
 * turns AI on; the model then downloads in the background. "My own server"
 * is Settings → AI's OpenAI-compatible provider; native Ollama stays in
 * Settings.
 */
export function StepAiBackend({ onBack, onFinish }: { onBack: () => void; onFinish: () => void }) {
  const { t } = useTranslation(['auth', 'settings']);
  const addLog = useLogStore((s) => s.addLog);
  const [backend, setBackend] = useState<Backend>('llamacpp');
  // See AiSettings: false on builds without llama.cpp and on Intel Macs, whose
  // GPU cannot run the Metal kernels. Null until probed — the card stays
  // enabled meanwhile rather than flickering disabled.
  const [embeddedAvailable, setEmbeddedAvailable] = useState<boolean | null>(null);
  const [catalog, setCatalog] = useState<CatalogModel[]>([]);
  const [downloads, setDownloads] = useState<Record<string, ModelDownloadProgress>>({});
  const [chatModelId, setChatModelId] = useState<string>('');
  const [embedModelId, setEmbedModelId] = useState<string>('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [orApiKey, setOrApiKey] = useState<string>('');
  const [orHasSavedKey, setOrHasSavedKey] = useState<boolean>(false);
  const [orChatModel, setOrChatModel] = useState<string>(DEFAULT_OPENROUTER_CHAT_MODEL);
  // Optional: empty means keyword-only search. A typed model must pass the
  // backend's dimension probe before it is saved (see handleContinue).
  const [orEmbedModel, setOrEmbedModel] = useState<string>('');
  // "Another model" is chosen: the id is typed instead of picked. The
  // catalogue cannot be listed here — that needs a saved key.
  const [orEmbedOther, setOrEmbedOther] = useState(false);
  // The OpenRouter embedding model that already passed the probe.
  const [orValidatedEmbed, setOrValidatedEmbed] = useState<string>('');
  // The remote server host whose disclosure was already confirmed, if any.
  const [disclosedHost, setDisclosedHost] = useState<string | null>(null);
  // The saved zero-data-retention choice, which the probe runs under.
  const [orZeroDataRetention, setOrZeroDataRetention] = useState(false);
  const [testStatus, setTestStatus] = useState<null | 'ok' | 'fail'>(null);
  const [testError, setTestError] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const refreshTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  // Model ids currently being linked (vs. downloaded) — lets the shared
  // model-download-progress event handler pick the right error message.
  // A ref (not state) because it's mutated inside the `listen` callback,
  // which is set up once and would otherwise close over a stale value.
  const linkingIds = useRef<Set<string>>(new Set());

  useEffect(() => {
    void (async () => {
      // Probe first: the embedded default below is only right where the runtime
      // can actually run. On an Intel Mac it cannot, and pre-selecting it walks
      // the user into downloading a multi-GB model that fails on first use.
      let embeddedOk: boolean | null = null;
      try {
        embeddedOk = (await api.detectAiCapability()).embeddedAiAvailable;
        setEmbeddedAvailable(embeddedOk);
        if (embeddedOk === false) setBackend('openrouter');
      } catch {
        // Probe failed — leave the card enabled and let the backend guard speak.
      }
      try {
        const cfg = await api.getAiConfig();
        // A stored `llamacpp` choice must not resurrect the unusable option:
        // this is exactly the state an already-affected install is in.
        if ((cfg.provider === 'llamacpp' && embeddedOk !== false) || cfg.provider === 'openrouter') {
          setBackend(cfg.provider);
        } else if (cfg.provider === 'openai_compatible') {
          setBackend('ownServer');
        }
        setDisclosedHost(cfg.server?.disclosedHost ?? null);
        setOrZeroDataRetention(!!cfg.zeroDataRetention);
        // Each card starts from the models its provider was last saved with
        // (the saved provider's are the ones in use), whichever is saved now.
        const { llamacpp, openrouter } = cfg.remembered;
        setOrChatModel(openrouter.model || DEFAULT_OPENROUTER_CHAT_MODEL);
        const orEmbed = openrouter.embeddingModel ?? '';
        setOrEmbedModel(orEmbed);
        setOrEmbedOther(orEmbed !== '' && !RECOMMENDED_OPENROUTER_EMBEDDING_MODELS.some((m) => m.id === orEmbed));
        setOrValidatedEmbed(cfg.openRouterValidatedEmbeddingModel ?? '');
        setOrHasSavedKey(!!cfg.hasApiKey);
        setChatModelId(llamacpp.model ?? '');
        setEmbedModelId(llamacpp.embeddingModel ?? '');
      } catch {
        // Non-fatal — first-run defaults stand.
      }
      try {
        const cat = await api.listCatalogModels();
        setCatalog(cat);
        setChatModelId((prev) => prev || cat.find((m) => m.kind === 'chat' && m.recommended)?.id || '');
        setEmbedModelId((prev) => prev || cat.find((m) => m.kind === 'embedding' && m.recommended)?.id || '');
      } catch {
        setCatalog([]);
      }
    })();

    const unlisten = listen<ModelDownloadProgress>('model-download-progress', (event) => {
      const progress = event.payload;
      if (!progress?.modelId || !progress?.status) return;
      const isLinking = linkingIds.current.has(progress.modelId);
      if (progress.status === 'error') {
        const detail = progress.error?.trim() || t('auth:onboarding.aiBackend.unknownError');
        setError(
          isLinking
            ? t('auth:onboarding.aiBackend.linkFailedFor', { modelId: progress.modelId, detail })
            : t('auth:onboarding.aiBackend.downloadFailedFor', { modelId: progress.modelId, detail }),
        );
        addLog('error', 'ai', `Model ${isLinking ? 'link' : 'download'} failed (${progress.modelId}): ${detail}`);
      }
      setDownloads((prev) => {
        if (progress.status === 'complete' || progress.status === 'error' || progress.status === 'cancelled') {
          linkingIds.current.delete(progress.modelId);
          const next = { ...prev };
          delete next[progress.modelId];
          if (progress.status === 'complete') {
            if (refreshTimer.current) clearTimeout(refreshTimer.current);
            refreshTimer.current = setTimeout(() => {
              void api
                .listCatalogModels()
                .then((cat) => {
                  setCatalog(cat);
                  // The currently-selected id may still be the initial
                  // recommended-model guess, which is never downloaded when
                  // the user downloads/links a different model first. If
                  // the current pick isn't actually local, adopt whichever
                  // model just finished — mirrors the backend's own
                  // auto-select-when-missing logic (finish_model_op) so
                  // Continue submits a model that actually exists on disk.
                  const completed = cat.find((m) => m.id === progress.modelId);
                  if (!completed) return;
                  if (completed.kind === 'chat') {
                    setChatModelId((prev) =>
                      cat.some((m) => m.id === prev && m.kind === 'chat' && m.isLocal) ? prev : completed.id,
                    );
                  } else {
                    setEmbedModelId((prev) =>
                      cat.some((m) => m.id === prev && m.kind === 'embedding' && m.isLocal) ? prev : completed.id,
                    );
                  }
                })
                .catch(() => {});
            }, 400);
          }
          return next;
        }
        return { ...prev, [progress.modelId]: progress };
      });
    });

    return () => {
      void unlisten.then((u) => u());
      if (refreshTimer.current) clearTimeout(refreshTimer.current);
    };
  }, [addLog, t]);

  const handleUseExistingFile = async (modelId: string) => {
    setError(null);
    let sourcePath: string | null;
    try {
      sourcePath = await openFileDialog({
        multiple: false,
        filters: [{ name: 'GGUF', extensions: ['gguf'] }],
      });
    } catch (err) {
      addLog('error', 'ai', `Failed to open file picker: ${errorText(err)}`);
      return;
    }
    if (!sourcePath) return; // User cancelled the picker.
    linkingIds.current.add(modelId);
    try {
      await api.linkLocalModel(modelId, sourcePath);
      addLog('info', 'ai', `Using existing file for ${modelId}: ${sourcePath}`);
    } catch (err) {
      linkingIds.current.delete(modelId);
      const msg = errorText(err);
      setError(t('auth:onboarding.aiBackend.linkFailed', { error: msg }));
      addLog('error', 'ai', `Failed to use existing file for ${modelId}: ${msg}`);
    }
  };

  const chatModels = catalog.filter((m) => m.kind === 'chat');
  const embedModels = catalog.filter((m) => m.kind === 'embedding');
  const hasLocalEmbed = embedModels.some((m) => m.isLocal);
  const localAction = primaryAction(catalog, chatModelId);

  const invalidateTest = () => {
    setTestStatus(null);
    setTestError(null);
  };

  const { none: noEmbedding, recommended: recommendedEmbeddings } = recommendedEmbeddingOptions(t);
  const orEmbedOptions = [
    noEmbedding,
    ...recommendedEmbeddings,
    { value: OTHER_EMBEDDING_MODEL, label: t('auth:onboarding.aiBackend.embeddingOther') },
  ];

  const orHasKey = orHasSavedKey || orApiKey.trim().length > 0;
  const canContinue =
    backend === 'llamacpp' ? hasLocalEmbed && localAction !== null : orHasKey && orChatModel.trim() !== '';

  const handleTestConnection = async () => {
    if (testing) return;
    setTesting(true);
    setTestStatus(null);
    setTestError(null);
    try {
      const apiKeyArg = orApiKey.trim() === '' ? null : orApiKey.trim();
      await api.testAiProvider('openrouter', orChatModel.trim(), apiKeyArg);
      setTestStatus('ok');
      addLog('success', 'ai', `OpenRouter test OK (${orChatModel.trim()})`);
    } catch (err) {
      const msg = errorText(err);
      setTestStatus('fail');
      setTestError(msg);
      addLog('error', 'ai', `OpenRouter test failed: ${msg}`);
    } finally {
      setTesting(false);
    }
  };

  const handleContinue = async () => {
    setBusy(true);
    setError(null);
    try {
      let model = chatModelId;
      let embedding: string | null = embedModelId;
      let apiKey: string | null = null;
      if (backend === 'llamacpp') {
        if (!embedding) embedding = embedModels.find((m) => m.isLocal)?.id || '';
        // Start the download first: it fails at once without the disk space
        // or memory for the model, and then nothing is saved. Asking again
        // after a failed save is harmless — the backend ignores a second
        // request for a model already downloading.
        if (localAction?.kind === 'download') {
          try {
            await api.startModelDownload(model);
            addLog('info', 'ai', `Started download: ${model}`);
          } catch (err) {
            const msg = errorText(err);
            setError(t('auth:onboarding.aiBackend.downloadFailed', { error: msg }));
            addLog('error', 'ai', `Model download failed: ${msg}`);
            return;
          }
        }
      } else {
        model = orChatModel.trim();
        embedding = orEmbedModel.trim();
        apiKey = orApiKey.trim() === '' ? null : orApiKey.trim();
        // An embedding model must fit the email index before it is saved:
        // nothing is written, and the wizard stays here, when the check fails.
        if (embedding !== '' && embedding !== orValidatedEmbed) {
          try {
            await api.validateOpenRouterEmbeddingModel(embedding, apiKey);
          } catch (err) {
            const msg = errorText(err);
            setError(
              orZeroDataRetention && isDataPolicyError(err)
                ? t('settings:openRouter.embeddingZdrBlocked', { model: embedding })
                : t('settings:openRouter.embeddingCheckFailed', { error: msg }),
            );
            addLog('error', 'ai', `OpenRouter embedding model ${embedding} cannot be used: ${msg}`);
            return;
          }
        }
      }
      await api.setAiConfig(backend, model, embedding, apiKey, 0, false);
      await useAiStore.getState().setEnabled(true);
      addLog('success', 'ai', `AI backend set to ${backend}`);
      onFinish();
    } catch (err) {
      const msg = errorText(err);
      setError(t('auth:onboarding.aiBackend.saveConfigFailed', { error: msg }));
      addLog('error', 'ai', `Failed to save AI configuration: ${msg}`);
    } finally {
      setBusy(false);
    }
  };

  const handleOpenHuggingFace = () => {
    const safe = getSafeExternalUrl(HUGGINGFACE_URL);
    if (!safe) return;
    void openExternal(safe).catch((err) => {
      addLog('error', 'ai', `Failed to open ${safe}: ${errorText(err)}`);
    });
  };

  return (
    <div className="space-y-5">
      {/* Pinned to the top of the wizard's scroll area so a failure is seen
          without scrolling; opaque because the form scrolls underneath. */}
      {error && (
        <div
          role="alert"
          className="sticky top-0 z-10 p-3 bg-red-50 border border-red-200 rounded text-red-700 text-sm"
        >
          {error}
        </div>
      )}
      <div className="space-y-2">
        <p className="text-sm text-gray-800 font-medium">{t('auth:onboarding.aiBackend.introPrivacy')}</p>
        <p className="text-xs text-gray-500">{t('auth:onboarding.aiBackend.introModels')}</p>
      </div>

      <div className="grid grid-cols-3 gap-2">
        <BackendCard
          selected={backend === 'llamacpp'}
          onSelect={() => setBackend('llamacpp')}
          title={t('auth:onboarding.aiBackend.embeddedTitle')}
          subtitle={t('auth:onboarding.aiBackend.embeddedSubtitle')}
          detail={t('auth:onboarding.aiBackend.embeddedDetail')}
          disabled={embeddedAvailable === false}
          disabledReason={t('auth:onboarding.aiBackend.embeddedUnavailable')}
        />
        <BackendCard
          selected={backend === 'ownServer'}
          onSelect={() => setBackend('ownServer')}
          title={t('auth:onboarding.aiBackend.ownServerTitle')}
          subtitle={t('auth:onboarding.aiBackend.ownServerSubtitle')}
          detail={t('auth:onboarding.aiBackend.ownServerDetail')}
        />
        <BackendCard
          selected={backend === 'openrouter'}
          onSelect={() => {
            setBackend('openrouter');
            invalidateTest();
          }}
          title={t('auth:onboarding.aiBackend.openrouterTitle')}
          subtitle={t('auth:onboarding.aiBackend.openrouterSubtitle')}
          detail={t('auth:onboarding.aiBackend.openrouterDetail')}
        />
      </div>

      {backend === 'llamacpp' && (
        <div className="space-y-4">
          <div className="space-y-1">
            <p className="text-sm text-gray-700">
              {t('auth:onboarding.aiBackend.modelsSourcePrefix')}{' '}
              <button
                type="button"
                onClick={handleOpenHuggingFace}
                className="text-primary-600 hover:text-primary-700 underline underline-offset-2 transition-colors"
              >
                {t('auth:onboarding.aiBackend.modelsSourceLink')}
              </button>
              {t('auth:onboarding.aiBackend.modelsSourceSuffix')}
            </p>
            <p className="text-xs text-gray-500">{t('auth:onboarding.aiBackend.embeddingBundled')}</p>
          </div>

          <div>
            <div className="flex items-baseline justify-between mb-1.5">
              <h3 className="text-sm font-semibold text-gray-800">{t('auth:onboarding.aiBackend.chatModel')}</h3>
              {localAction && (
                <span className={`text-xs ${localAction.kind === 'start' ? 'text-green-600' : 'text-gray-500'}`}>
                  {localAction.kind === 'start'
                    ? t('auth:onboarding.aiBackend.ready')
                    : t('auth:onboarding.aiBackend.downloadsInBackground')}
                </span>
              )}
            </div>
            <p className="text-xs text-gray-500 mb-2">{t('auth:onboarding.aiBackend.chatHelp')}</p>
            <div className="space-y-1.5">
              {chatModels.length === 0 && (
                <div className="text-xs text-gray-500 italic">{t('auth:onboarding.aiBackend.noCatalog')}</div>
              )}
              {chatModels.map((m) => (
                <CompactModelRow
                  key={m.id}
                  model={m}
                  isSelected={chatModelId === m.id}
                  progress={downloads[m.id] ?? null}
                  onSelect={() => setChatModelId(m.id)}
                  onUseExistingFile={() => void handleUseExistingFile(m.id)}
                />
              ))}
            </div>
          </div>
        </div>
      )}

      {backend === 'ownServer' && (
        <OwnServerForm
          catalog={catalog}
          embeddedAvailable={embeddedAvailable}
          disclosedHost={disclosedHost}
          onFinish={onFinish}
          onUseAppAi={() => setBackend('llamacpp')}
        />
      )}

      {backend === 'openrouter' && (
        <div className="space-y-3">
          <div>
            <label className="block text-xs font-medium text-gray-700 mb-1">
              {t('auth:onboarding.aiBackend.apiKey')}
              {orHasSavedKey && (
                <span className="text-gray-500 font-normal"> {t('auth:onboarding.aiBackend.apiKeySaved')}</span>
              )}
            </label>
            <input
              type="password"
              value={orApiKey}
              onChange={(e) => {
                setOrApiKey(e.target.value);
                invalidateTest();
              }}
              placeholder={
                orHasSavedKey
                  ? t('auth:onboarding.aiBackend.apiKeyPlaceholderSaved')
                  : t('auth:onboarding.aiBackend.apiKeyPlaceholder')
              }
              className="w-full bg-white text-gray-900 border border-gray-300 rounded px-3 py-2 text-sm focus:border-primary-500 outline-none font-mono"
            />
            <p className="text-[11px] text-gray-500 mt-1">
              {t('auth:onboarding.aiBackend.apiKeyHelpPart1', {
                store: t(credentialStoreKey(api.currentPlatform())),
              })}{' '}
              <span className="text-gray-500">{t('auth:onboarding.aiBackend.apiKeyHelpUrl')}</span>
              {t('auth:onboarding.aiBackend.apiKeyHelpDot')}
            </p>
          </div>

          <div className="grid grid-cols-2 gap-2">
            <div>
              <label className="block text-xs font-medium text-gray-700 mb-1">
                {t('auth:onboarding.aiBackend.chatModel')}
              </label>
              <input
                type="text"
                value={orChatModel}
                onChange={(e) => {
                  setOrChatModel(e.target.value);
                  invalidateTest();
                }}
                placeholder={DEFAULT_OPENROUTER_CHAT_MODEL}
                className="w-full bg-white text-gray-900 border border-gray-300 rounded px-3 py-2 text-sm focus:border-primary-500 outline-none font-mono"
              />
            </div>
            <div>
              <label className="block text-xs font-medium text-gray-700 mb-1">
                {t('auth:onboarding.aiBackend.embeddingModel')}
              </label>
              <Select
                value={orEmbedOther ? OTHER_EMBEDDING_MODEL : orEmbedModel}
                options={orEmbedOptions}
                onChange={(value) => {
                  setOrEmbedOther(value === OTHER_EMBEDDING_MODEL);
                  setOrEmbedModel(value === OTHER_EMBEDDING_MODEL ? '' : value);
                  invalidateTest();
                }}
                ariaLabel={t('auth:onboarding.aiBackend.embeddingModel')}
                fullWidth
              />
              {orEmbedOther && (
                <input
                  type="text"
                  value={orEmbedModel}
                  onChange={(e) => {
                    setOrEmbedModel(e.target.value);
                    invalidateTest();
                  }}
                  placeholder={t('auth:onboarding.aiBackend.embeddingModelPlaceholder')}
                  className="mt-2 w-full bg-white text-gray-900 border border-gray-300 rounded px-3 py-2 text-sm focus:border-primary-500 outline-none font-mono"
                />
              )}
            </div>
          </div>
          <p className="text-[11px] text-gray-500">{t('settings:openRouter.embeddingNotice')}</p>
          {orEmbedModel.trim() !== '' && orEmbedModel.trim() !== orValidatedEmbed && (
            <p className="text-[11px] text-amber-600">{t('auth:onboarding.aiBackend.embeddingNeedsCheck')}</p>
          )}

          <div className="flex items-center gap-3">
            <button
              type="button"
              onClick={() => void handleTestConnection()}
              disabled={testing || !orHasKey || orChatModel.trim() === ''}
              className="px-3 py-1.5 text-xs bg-gray-100 hover:bg-gray-200 text-gray-800 rounded disabled:opacity-50 disabled:cursor-not-allowed transition-colors"
            >
              {testing ? t('auth:onboarding.aiBackend.testing') : t('auth:onboarding.aiBackend.testConnection')}
            </button>
            {testStatus === 'ok' && (
              <span className="text-xs text-green-600">{t('auth:onboarding.aiBackend.testOk')}</span>
            )}
            {testStatus === 'fail' && (
              <span className="text-xs text-red-600 truncate" title={testError ?? undefined}>
                ✗ {testError || t('auth:onboarding.aiBackend.testFailFallback')}
              </span>
            )}
            {testStatus === null && !testing && (
              <span className="text-[11px] text-gray-500">{t('auth:onboarding.aiBackend.testOptional')}</span>
            )}
          </div>
        </div>
      )}

      <div className="flex justify-between">
        <button
          onClick={onBack}
          className="px-4 py-2 text-sm text-gray-500 hover:text-gray-800 hover:bg-gray-100 rounded transition-colors"
        >
          {t('auth:onboarding.aiBackend.back')}
        </button>
        {/* "My own server" saves from its own form. */}
        {backend !== 'ownServer' && (
          <button
            type="button"
            data-testid="ai-backend-primary"
            onClick={() => void handleContinue()}
            disabled={!canContinue || busy}
            className="px-5 py-2 bg-primary-600 text-white rounded text-sm hover:bg-primary-500 disabled:opacity-50 disabled:cursor-not-allowed"
            title={
              !canContinue
                ? backend === 'openrouter'
                  ? t('auth:onboarding.aiBackend.continueTitleOpenrouter')
                  : t('auth:onboarding.aiBackend.continueTitleChat')
                : undefined
            }
          >
            {busy
              ? t('auth:onboarding.aiBackend.saving')
              : backend === 'llamacpp' && localAction?.kind === 'download'
                ? t('auth:onboarding.aiBackend.downloadAndStart', { size: formatBytes(localAction.bytes) })
                : t('auth:onboarding.aiBackend.start')}
          </button>
        )}
      </div>
    </div>
  );
}

function BackendCard({
  selected,
  onSelect,
  title,
  subtitle,
  detail,
  disabled,
  disabledReason,
}: {
  selected: boolean;
  onSelect: () => void;
  title: string;
  subtitle: string;
  detail: string;
  /** Inert + greyed out; see ProviderTab for why the embedded runtime needs this. */
  disabled?: boolean;
  disabledReason?: string;
}) {
  return (
    <button
      type="button"
      onClick={disabled ? undefined : onSelect}
      disabled={disabled}
      title={disabled ? disabledReason : undefined}
      className={`text-left p-3 rounded-lg border-2 transition-colors ${
        disabled
          ? 'border-gray-200 bg-gray-50 cursor-not-allowed opacity-60'
          : selected
            ? 'border-primary-500 bg-primary-50'
            : 'border-gray-200 bg-white hover:border-gray-300'
      }`}
    >
      <div className={`text-sm font-semibold ${disabled ? 'text-gray-500' : 'text-gray-900'}`}>{title}</div>
      <div className={`text-xs mt-0.5 ${selected && !disabled ? 'text-primary-600' : 'text-gray-500'}`}>{subtitle}</div>
      <div className="text-xs text-gray-500 mt-1">{disabled ? (disabledReason ?? detail) : detail}</div>
    </button>
  );
}

function formatBytes(bytes: number): string {
  if (bytes === 0) return '0 B';
  const gb = bytes / 1e9;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  const mb = bytes / 1e6;
  return `${mb.toFixed(0)} MB`;
}

/** A chat model to choose, on disk or not: the step's primary button
 *  downloads the chosen one. A model file already on disk elsewhere can be
 *  linked instead. */
function CompactModelRow({
  model,
  isSelected,
  progress,
  onSelect,
  onUseExistingFile,
}: {
  model: CatalogModel;
  isSelected: boolean;
  progress: ModelDownloadProgress | null;
  onSelect: () => void;
  onUseExistingFile: () => void;
}) {
  const { t } = useTranslation(['auth']);
  const isDownloading = progress !== null && progress.status === 'downloading';
  const isVerifying = progress?.status === 'verifying';
  const pct =
    progress && progress.totalBytes > 0 ? Math.round((progress.downloadedBytes / progress.totalBytes) * 100) : 0;

  return (
    <div
      className={`p-2.5 rounded border transition-colors ${
        isSelected ? 'border-primary-600 bg-primary-50' : 'border-gray-200 bg-white'
      }`}
    >
      <div className="flex items-start justify-between gap-2">
        <div className="flex items-start gap-2 min-w-0 flex-1">
          <button
            type="button"
            data-testid={`choose-model-${model.id}`}
            onClick={onSelect}
            className="mt-0.5 flex-shrink-0"
            title={t('auth:onboarding.aiBackend.useThisModel')}
          >
            <div
              className={`w-4 h-4 rounded-full border-2 flex items-center justify-center ${
                isSelected ? 'border-primary-500' : 'border-gray-400'
              }`}
            >
              {isSelected && <div className="w-2 h-2 rounded-full bg-primary-500" />}
            </div>
          </button>
          <div className="min-w-0">
            <div className="flex items-center gap-1.5 flex-wrap">
              <span className="text-xs font-medium text-gray-800">{model.displayName}</span>
              {model.recommended && (
                <span className="text-[10px] px-1.5 py-0.5 bg-primary-50 text-primary-700 rounded border border-primary-200">
                  {t('auth:onboarding.aiBackend.recommendedBadge')}
                </span>
              )}
              {model.isLocal && (
                <span className="text-[10px] px-1.5 py-0.5 bg-green-50 text-green-700 rounded border border-green-200">
                  {model.isLinked
                    ? t('auth:onboarding.aiBackend.linkedBadge')
                    : t('auth:onboarding.aiBackend.downloadedBadge')}
                </span>
              )}
            </div>
            <div className="text-[11px] text-gray-500 mt-0.5">
              {t('auth:onboarding.aiBackend.modelMeta', {
                minRam: model.minRamGb,
                size: formatBytes(model.sizeBytes),
                license: model.license,
              })}
            </div>
          </div>
        </div>
        {!model.isLocal && !isDownloading && !isVerifying && (
          <button
            type="button"
            onClick={onUseExistingFile}
            className="flex-shrink-0 px-2 py-1 text-xs text-gray-700 hover:text-gray-900 hover:bg-gray-100 rounded border border-gray-300 transition-colors"
          >
            {t('auth:onboarding.aiBackend.useExistingFile')}
          </button>
        )}
      </div>

      {(isDownloading || isVerifying) && progress && (
        <div className="mt-2">
          <div className="flex items-center justify-between text-[11px] text-gray-500 mb-1">
            <span>
              {isVerifying
                ? t('auth:onboarding.aiBackend.verifying')
                : `${formatBytes(progress.downloadedBytes)} / ${formatBytes(progress.totalBytes)}`}
            </span>
            {isDownloading && <span>{pct}%</span>}
          </div>
          <div className="h-1 bg-gray-200 rounded-full overflow-hidden">
            <div
              className={`h-full rounded-full transition-all ${isVerifying ? 'bg-yellow-500' : 'bg-primary-500'}`}
              style={{ width: isVerifying ? '100%' : `${pct}%` }}
            />
          </div>
        </div>
      )}
    </div>
  );
}
