import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { DataLocationLine } from '@/components/DataLocation/DataLocationLine';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';

/** Bytes to GB the way the model catalog and the docs print them: decimal,
 *  one place. */
function gb(bytes: number): string {
  return (bytes / 1e9).toFixed(1);
}

/** AI or not. Choosing only reports it: the wizard writes `ai_enabled` —
 *  `false` for "Without AI" here, `true` once the engine step has saved. */
export function StepAiChoice({ onChoose }: { onChoose: (choice: 'ai' | 'plain') => Promise<void> }) {
  const { t } = useTranslation(['auth']);
  const addLog = useLogStore((s) => s.addLog);
  // Capability is RAM-based and platform-neutral. Keying this off
  // `appleSilicon`, as it used to, defaulted every Linux and Windows machine to
  // the no-AI client no matter how much memory it had.
  const [capability, setCapability] = useState<api.AiCapability | null>(null);
  const [choice, setChoice] = useState<'ai' | 'plain' | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The download of the chat model the engine step will pre-select: the one
  // the catalog recommends for this machine's memory and GPU.
  const [recommendedBytes, setRecommendedBytes] = useState<number | null>(null);

  useEffect(() => {
    api
      .detectAiCapability()
      .then((cap) => {
        setCapability(cap);
        setChoice(cap.localAiCapable ? 'ai' : 'plain');
      })
      .catch(() => {
        // Probe failed: recommend the option that always works.
        setCapability(null);
        setChoice('plain');
      });
    api
      .listCatalogModels()
      .then((catalog) => {
        const recommended = catalog.find((m) => m.kind === 'chat' && m.recommended);
        setRecommendedBytes(recommended ? recommended.sizeBytes : null);
      })
      .catch(() => setRecommendedBytes(null));
  }, []);

  const capable = capability?.localAiCapable ?? null;
  // A build compiled without the embedded runtime cannot run local AI at all.
  // Offering it anyway is what produced "Ollama warmup failed" on a machine the
  // user had deliberately configured for embedded AI.
  const unavailable = capability !== null && !capability.embeddedAiAvailable;
  const ramCopy = {
    ram: String(capability?.totalRamGb ?? 0),
    minRam: String(capability?.minRamGbForLocalAi ?? 0),
    minDisk: gb(capability?.minDownloadBytesForLocalAi ?? 0),
  };
  const hardwareLine =
    recommendedBytes === null
      ? t('auth:onboarding.aiChoice.useAiHardwareSmallest', ramCopy)
      : t('auth:onboarding.aiChoice.useAiHardware', { minRam: ramCopy.minRam, disk: gb(recommendedBytes) });

  const handleContinue = async () => {
    if (!choice) return;
    setSubmitting(true);
    setError(null);
    try {
      await onChoose(choice);
    } catch (err) {
      const message = errorText(err);
      setError(message);
      addLog('error', 'ai', `Failed to save the AI choice: ${message}`);
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="space-y-5">
      {error && (
        <div role="alert" className="p-3 bg-red-50 border border-red-200 rounded text-red-700 text-sm">
          {error}
        </div>
      )}
      <p className="text-sm text-gray-500">{t('auth:onboarding.aiChoice.intro')}</p>

      <div className="grid grid-cols-2 gap-3">
        <ChoiceCard
          selected={choice === 'ai'}
          disabled={unavailable}
          onSelect={() => {
            if (!unavailable) setChoice('ai');
          }}
          title={t('auth:onboarding.aiChoice.useAi')}
          subtitle={
            unavailable
              ? t('auth:onboarding.aiChoice.useAiUnavailable')
              : capable === true
                ? t('auth:onboarding.aiChoice.useAiRecommended')
                : capable === false
                  ? t('auth:onboarding.aiChoice.useAiAvailable', ramCopy)
                  : t('auth:onboarding.aiChoice.detecting')
          }
        >
          <ul className="text-xs text-gray-500 space-y-1.5 mt-2">
            <li>{t('auth:onboarding.aiChoice.useAiBullet1')}</li>
            <li>{t('auth:onboarding.aiChoice.useAiBullet2')}</li>
            <li>{t('auth:onboarding.aiChoice.useAiBullet3')}</li>
            <li>{t('auth:onboarding.aiChoice.useAiBullet4')}</li>
          </ul>
          <p className="text-[11px] text-gray-500 mt-3">{hardwareLine}</p>
        </ChoiceCard>

        <ChoiceCard
          selected={choice === 'plain'}
          onSelect={() => setChoice('plain')}
          title={t('auth:onboarding.aiChoice.plain')}
          subtitle={
            capable === false ? t('auth:onboarding.aiChoice.plainRecommended') : t('auth:onboarding.aiChoice.plainNoAi')
          }
        >
          <ul className="text-xs text-gray-500 space-y-1.5 mt-2">
            <li>{t('auth:onboarding.aiChoice.plainBullet1')}</li>
            <li>{t('auth:onboarding.aiChoice.plainBullet2')}</li>
            <li>{t('auth:onboarding.aiChoice.plainBullet3')}</li>
            <li>{t('auth:onboarding.aiChoice.plainBullet4')}</li>
            <li>{t('auth:onboarding.aiChoice.plainBullet5')}</li>
          </ul>
          <p className="text-[11px] text-gray-500 mt-3">{t('auth:onboarding.aiChoice.plainTurnOnLater')}</p>
        </ChoiceCard>
      </div>

      <p className="text-xs text-gray-500">{t('auth:onboarding.aiChoice.reversible')}</p>

      <div className="flex items-end justify-between gap-4">
        <DataLocationLine />
        <button
          onClick={() => void handleContinue()}
          disabled={!choice || submitting}
          className="shrink-0 px-5 py-2 bg-primary-600 text-white rounded text-sm hover:bg-primary-500 disabled:opacity-50 disabled:cursor-not-allowed"
        >
          {submitting ? t('auth:onboarding.aiChoice.saving') : t('auth:onboarding.aiChoice.continue')}
        </button>
      </div>
    </div>
  );
}

function ChoiceCard({
  selected,
  disabled = false,
  onSelect,
  title,
  subtitle,
  children,
}: {
  selected: boolean;
  disabled?: boolean;
  onSelect: () => void;
  title: string;
  subtitle: string;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onSelect}
      disabled={disabled}
      className={`text-left p-4 rounded-lg border-2 transition-colors ${
        disabled
          ? 'border-gray-200 bg-gray-50 opacity-50 cursor-not-allowed'
          : selected
            ? 'border-primary-500 bg-primary-50'
            : 'border-gray-200 bg-white hover:border-gray-300'
      }`}
    >
      <div className="text-sm font-semibold text-gray-900">{title}</div>
      <div className={`text-xs mt-0.5 ${selected ? 'text-primary-600' : 'text-gray-500'}`}>{subtitle}</div>
      {children}
    </button>
  );
}
