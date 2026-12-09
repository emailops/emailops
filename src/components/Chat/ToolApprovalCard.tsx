import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { answerToolApproval } from '@/lib/api';
import { errorText } from '@/lib/errors';
import { renderArguments, splitToolName } from '@/lib/toolApproval';
import { useChatStore } from '@/stores/chatStore';
import { useLogStore } from '@/stores/logStore';

interface ToolApprovalCardProps {
  messageId: string;
}

/**
 * The question the chat asks before it calls another app's tool: which
 * server, which tool, and exactly the arguments that would be sent. Nothing
 * leaves the machine until the user allows it. "Always allow" also stops
 * asking for that tool (undone in Settings). No button takes the focus on
 * mount, so a key already on its way down cannot answer for the user.
 */
export function ToolApprovalCard({ messageId }: ToolApprovalCardProps) {
  const { t } = useTranslation(['chat']);
  const request = useChatStore((s) => s.pendingApprovals[messageId]);
  const addLog = useLogStore((s) => s.addLog);
  const [answered, setAnswered] = useState<string | null>(null);

  if (!request) return null;
  const { server, tool } = splitToolName(request.tool);
  const waiting = answered === request.requestId;

  const answer = async (approved: boolean, always = false) => {
    setAnswered(request.requestId);
    try {
      if (always) await answerToolApproval(request.requestId, true, true);
      else await answerToolApproval(request.requestId, approved);
      const outcome = always ? 'always allowed' : approved ? 'allowed' : 'denied';
      addLog('info', 'ai', `External tool ${request.tool} ${outcome}`);
    } catch (err) {
      setAnswered(null);
      addLog('error', 'ai', `Could not answer the external tool request: ${errorText(err)}`);
    }
  };

  return (
    <div
      data-testid="chat-tool-approval"
      className="mt-2 rounded-md border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-900"
    >
      <p className="font-medium">{t('chat:toolApproval.title')}</p>
      <dl className="mt-1 grid grid-cols-[auto_1fr] gap-x-2 gap-y-0.5">
        <dt className="opacity-70">{t('chat:toolApproval.server')}</dt>
        <dd data-testid="chat-tool-approval-server" className="font-mono break-all">
          {server}
        </dd>
        <dt className="opacity-70">{t('chat:toolApproval.tool')}</dt>
        <dd data-testid="chat-tool-approval-tool" className="font-mono break-all">
          {tool}
        </dd>
      </dl>
      <p className="mt-1 opacity-70">{t('chat:toolApproval.arguments')}</p>
      <pre
        data-testid="chat-tool-approval-arguments"
        className="mt-0.5 max-h-48 overflow-auto rounded border border-amber-200 bg-white p-2 text-[11px] text-gray-800 whitespace-pre-wrap break-all"
      >
        {renderArguments(request.arguments)}
      </pre>
      <div className="mt-2 flex flex-wrap gap-2">
        <button
          type="button"
          data-testid="chat-tool-approval-allow"
          disabled={waiting}
          onClick={() => void answer(true)}
          className="px-2.5 py-1 rounded bg-primary-600 text-white hover:bg-primary-500 disabled:opacity-50"
        >
          {t('chat:toolApproval.allow')}
        </button>
        <button
          type="button"
          data-testid="chat-tool-approval-always"
          disabled={waiting}
          onClick={() => void answer(true, true)}
          className="px-2.5 py-1 rounded bg-gray-100 text-gray-800 hover:bg-gray-200 disabled:opacity-50"
        >
          {t('chat:toolApproval.alwaysAllow')}
        </button>
        <button
          type="button"
          data-testid="chat-tool-approval-deny"
          disabled={waiting}
          onClick={() => void answer(false)}
          className="px-2.5 py-1 rounded bg-gray-100 text-gray-800 hover:bg-gray-200 disabled:opacity-50"
        >
          {t('chat:toolApproval.deny')}
        </button>
      </div>
      <p className="mt-1.5 opacity-70">{t('chat:toolApproval.alwaysHint')}</p>
    </div>
  );
}
