import { useTranslation } from 'react-i18next';
import { DocxViewer } from '@/components/Attachments/DocxViewer';
import { PdfViewer } from '@/components/Attachments/PdfViewer';
import { EmailBody } from '@/components/EmailView/EmailBody';
import { dataUrlToBase64, decodeDataUrlText, saveToDownloads } from '@/lib/download';
import { isDocxAttachment } from '@/lib/mimeType';
import type { AttachmentViewTab } from '@/stores/emailStore';

interface AttachmentTabViewProps {
  tab: AttachmentViewTab;
  onClose: () => void;
}

export function AttachmentTabView({ tab, onClose }: AttachmentTabViewProps) {
  const { t } = useTranslation(['attachments', 'common']);
  // Normalize MIME parameters (e.g. `text/html; charset=utf-8` -> `text/html`)
  // so parameterized HTML/XHTML and SVG/images never bypass the safe renderers.
  const baseMime = tab.mimeType.split(';')[0].trim().toLowerCase();
  const isHtmlLike = baseMime === 'text/html' || baseMime === 'application/xhtml+xml';
  const isImage = baseMime.startsWith('image/');
  return (
    <div className="flex-1 flex flex-col overflow-hidden bg-white">
      <div className="flex items-center gap-2 px-4 py-2 border-b border-gray-200 flex-shrink-0 bg-gray-50">
        <AttachmentIcon mimeType={baseMime} />
        <span className="text-sm font-medium text-gray-700 truncate flex-1">{tab.filename}</span>
        {!tab.isLoading && tab.dataUrl && (
          <button
            onClick={() => void saveToDownloads(tab.filename, dataUrlToBase64(tab.dataUrl))}
            className="p-1 text-gray-400 hover:text-gray-600 hover:bg-gray-200 rounded transition-colors flex-shrink-0"
            title={t('attachments:viewer.download')}
          >
            <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeWidth={2}
                d="M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4"
              />
            </svg>
          </button>
        )}
        <button
          onClick={onClose}
          className="p-1 text-gray-400 hover:text-gray-600 hover:bg-gray-200 rounded transition-colors flex-shrink-0"
          title={t('common:actions.close')}
        >
          <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
          </svg>
        </button>
      </div>

      <div className="flex-1 overflow-hidden">
        {tab.isLoading ? (
          <div className="flex items-center justify-center h-full">
            <div className="text-center">
              <div className="animate-spin rounded-full h-8 w-8 border-b-2 border-primary-600 mx-auto" />
              <p className="mt-2 text-sm text-gray-500">Loading {tab.filename}…</p>
            </div>
          </div>
        ) : !tab.dataUrl ? (
          <div className="flex items-center justify-center h-full">
            <p className="text-sm text-gray-500">{t('attachments:viewer.loadFailed')}</p>
          </div>
        ) : baseMime === 'text/plain' || baseMime === 'text/markdown' ? (
          <pre className="w-full h-full overflow-auto p-6 text-sm text-gray-700 whitespace-pre-wrap font-mono leading-relaxed">
            {decodeDataUrlText(tab.dataUrl)}
          </pre>
        ) : baseMime === 'application/pdf' ? (
          <PdfViewer key={tab.id} dataUrl={tab.dataUrl} title={tab.filename} />
        ) : isDocxAttachment(baseMime, tab.filename) ? (
          <DocxViewer
            key={tab.id}
            dataUrl={tab.dataUrl}
            title={tab.filename}
            accountId={tab.accountId}
            senderEmail={tab.senderEmail}
          />
        ) : isHtmlLike ? (
          <div className="h-full overflow-auto p-4">
            <EmailBody html={decodeDataUrlText(tab.dataUrl)} accountId={tab.accountId} senderEmail={tab.senderEmail} />
          </div>
        ) : isImage ? (
          // Render images (including SVG) via `<img>`, never an iframe: browsers
          // disable script execution and external subresource loads inside
          // `<img>` SVGs, preventing remote tracking beacons.
          <div className="w-full h-full overflow-auto flex items-center justify-center p-4">
            <img src={tab.dataUrl} alt={tab.filename} className="max-w-full max-h-full object-contain" />
          </div>
        ) : (
          // The MIME type is whatever the sender declared, so anything framed
          // here is untrusted. An empty sandbox applies every restriction
          // (scripts, forms, popups, same-origin) yet still renders static content.
          <iframe
            src={tab.dataUrl}
            title={tab.filename}
            className="w-full h-full border-none"
            sandbox=""
            referrerPolicy="no-referrer"
          />
        )}
      </div>
    </div>
  );
}

function AttachmentIcon({ mimeType }: { mimeType: string }) {
  if (mimeType === 'application/pdf') {
    return (
      <svg className="w-4 h-4 flex-shrink-0 text-red-500" fill="currentColor" viewBox="0 0 20 20">
        <path
          fillRule="evenodd"
          d="M4 4a2 2 0 012-2h4.586A2 2 0 0112 2.586L15.414 6A2 2 0 0116 7.414V16a2 2 0 01-2 2H6a2 2 0 01-2-2V4zm2 6a1 1 0 011-1h6a1 1 0 110 2H7a1 1 0 01-1-1zm1 3a1 1 0 100 2h6a1 1 0 100-2H7z"
          clipRule="evenodd"
        />
      </svg>
    );
  }
  if (mimeType === 'text/html') {
    return (
      <svg className="w-4 h-4 flex-shrink-0 text-orange-500" fill="none" stroke="currentColor" viewBox="0 0 24 24">
        <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M10 20l4-16m4 4l4 4-4 4M6 16l-4-4 4-4" />
      </svg>
    );
  }
  return (
    <svg className="w-4 h-4 flex-shrink-0 text-gray-400" fill="none" stroke="currentColor" viewBox="0 0 24 24">
      <path
        strokeLinecap="round"
        strokeLinejoin="round"
        strokeWidth={2}
        d="M9 12h6m-6 4h6m2 5H7a2 2 0 01-2-2V5a2 2 0 012-2h5.586a1 1 0 01.707.293l5.414 5.414a1 1 0 01.293.707V19a2 2 0 01-2 2z"
      />
    </svg>
  );
}
