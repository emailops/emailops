import { useTranslation } from 'react-i18next';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { useAiStore } from '@/stores/aiStore';
import { stoppedDownload, useChatModelStatusStore } from '@/stores/chatModelStatusStore';
import { useLogStore } from '@/stores/logStore';

/** Status-bar line for a chat model download that stopped — failed in this
 *  session, or interrupted with part of the file on disk — with the button
 *  that resumes it. A running download shows in BackgroundActivityStatus. */
export function ModelDownloadStatus() {
  const { t } = useTranslation(['dashboard']);
  const { enabled } = useAiStore();
  const status = useChatModelStatusStore((s) => s.status);
  const lastError = useChatModelStatusStore((s) => s.lastError);
  const recordError = useChatModelStatusStore((s) => s.recordError);
  const addLog = useLogStore((s) => s.addLog);

  const stopped = stoppedDownload(status, lastError, enabled);
  if (!stopped) return null;

  const resume = () => {
    api.startModelDownload(stopped.modelId).catch((err: unknown) => {
      const message = errorText(err);
      recordError(message);
      addLog('error', 'ai', t('dashboard:modelDownload.startFailed', { message }));
    });
  };

  const failed = stopped.kind === 'failed';
  return (
    <span
      data-testid="model-download-status"
      title={failed ? stopped.error : undefined}
      className={`flex min-w-0 items-center gap-1.5 text-[11px] ${failed ? 'text-red-600' : 'text-amber-700'}`}
    >
      <span className="truncate">
        {failed
          ? t('dashboard:modelDownload.failed')
          : t('dashboard:modelDownload.interrupted', { percent: stopped.percent })}
      </span>
      <button type="button" onClick={resume} className="shrink-0 font-medium underline hover:no-underline">
        {failed ? t('dashboard:modelDownload.retry') : t('dashboard:modelDownload.resume')}
      </button>
    </span>
  );
}
