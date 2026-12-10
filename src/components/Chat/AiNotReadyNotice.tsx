import { useTranslation } from 'react-i18next';
import { formatBytes } from '@/components/Settings/AiSettings/helpers';
import * as api from '@/lib/api';
import { progressKey } from '@/lib/backgroundActivity';
import { errorText } from '@/lib/errors';
import { useActivityStore } from '@/stores/activityStore';
import { chatNotice, useChatModelBlocking, useChatModelStatusStore } from '@/stores/chatModelStatusStore';
import { useLogStore } from '@/stores/logStore';

/** Above the chat input while the chat model is missing: the download and
 *  its progress, a stopped download to resume, the model to download, or a
 *  model to pick in Settings. The chat input is disabled meanwhile
 *  (`chatModelBlocking`). */
export function AiNotReadyNotice() {
  const { t } = useTranslation(['chat']);
  const blocking = useChatModelBlocking();
  const status = useChatModelStatusStore((s) => s.status);
  const recordError = useChatModelStatusStore((s) => s.recordError);
  const addLog = useLogStore((s) => s.addLog);
  const notice = chatNotice(status);
  const progress = useActivityStore((s) =>
    notice?.kind === 'downloading' ? s.progress[progressKey('modelDownload', notice.modelId)] : undefined,
  );

  if (!blocking || !notice) return null;

  const start = (modelId: string) => {
    api.startModelDownload(modelId).catch((err: unknown) => {
      const message = errorText(err);
      recordError(message);
      addLog('error', 'ai', t('chat:aiNotReady.startFailed', { message }));
    });
  };

  let text: string;
  let action: { label: string; modelId: string } | null = null;
  switch (notice.kind) {
    case 'downloading':
      text = t('chat:aiNotReady.downloading');
      if (progress?.phase === 'verifying') text += ` · ${t('chat:aiNotReady.verifying')}`;
      else if (progress?.total) text += ` · ${Math.round((progress.current / progress.total) * 100)}%`;
      break;
    case 'interrupted':
      text = t('chat:aiNotReady.interrupted', { percent: notice.percent });
      action = { label: t('chat:aiNotReady.resume'), modelId: notice.modelId };
      break;
    case 'download':
      text = t('chat:aiNotReady.needsModel', { name: notice.name });
      action = {
        label: t('chat:aiNotReady.download', { size: formatBytes(notice.totalBytes) }),
        modelId: notice.modelId,
      };
      break;
    case 'chooseAnother':
      // No chat model configured at all: there is no name to give.
      text = notice.name ? t('chat:aiNotReady.chooseAnother', { name: notice.name }) : t('chat:aiNotReady.chooseModel');
      break;
  }

  return (
    <div
      data-testid="ai-not-ready-notice"
      className="flex items-center gap-2 border-t border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-800"
    >
      <span className="min-w-0 flex-1">{text}</span>
      {action && (
        <button
          type="button"
          onClick={() => action && start(action.modelId)}
          className="shrink-0 rounded border border-amber-300 bg-white px-2 py-0.5 font-medium hover:bg-amber-100"
        >
          {action.label}
        </button>
      )}
    </div>
  );
}
