import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import {
  type McpOverview,
  type McpServerInfo,
  type McpToolInfo,
  mcpAddServer,
  mcpEditServer,
  mcpOverview,
  mcpRefreshTools,
  mcpRemoveServer,
  mcpServerUrl,
  mcpSetToolAlwaysAllow,
  mcpSetToolEnabled,
} from '@/lib/api';
import { errorText, isAppErrorPayload } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';
import { useOverlay } from '@/stores/overlayStore';
import { SkillSwitch } from '../Skills/SkillSwitch';
import { SettingsPanel } from './SettingsPanel';

const INPUT_CLASS = 'w-full px-3 py-1.5 text-sm border border-gray-300 rounded bg-white text-gray-900';
const BUTTON_CLASS = 'px-3 py-1.5 text-xs rounded bg-gray-100 hover:bg-gray-200 text-gray-800 disabled:opacity-50';

// Why the backend will not offer a tool (`services::mcp::offerable`).
const NOT_OFFERABLE_KEYS: Record<string, NotOfferableKey | undefined> = {
  needs_headers: 'settings:externalTools.notOfferable.needs_headers',
  unsupported_schema: 'settings:externalTools.notOfferable.unsupported_schema',
  unsafe_schema: 'settings:externalTools.notOfferable.unsafe_schema',
  schema_too_large: 'settings:externalTools.notOfferable.schema_too_large',
  name_too_long: 'settings:externalTools.notOfferable.name_too_long',
};
type NotOfferableKey =
  | 'settings:externalTools.notOfferable.needs_headers'
  | 'settings:externalTools.notOfferable.unsupported_schema'
  | 'settings:externalTools.notOfferable.unsafe_schema'
  | 'settings:externalTools.notOfferable.schema_too_large'
  | 'settings:externalTools.notOfferable.name_too_long';

/** The stored schema as indented JSON; as stored if it does not parse. */
function prettySchema(schema: string): string {
  try {
    return JSON.stringify(JSON.parse(schema), null, 2);
  } catch {
    return schema;
  }
}

interface HostDisclosureDialogProps {
  host: string;
  confirmLabel: string;
  onCancel: () => void;
  onConfirm: () => void;
}

/** Shown before a server on another machine is saved: the assistant will be
 *  able to send text from the user's mail there. */
function HostDisclosureDialog({ host, confirmLabel, onCancel, onConfirm }: HostDisclosureDialogProps) {
  useOverlay();
  const { t } = useTranslation(['common', 'settings']);
  return (
    <div data-testid="mcp-disclosure" className="fixed inset-0 z-[60] flex items-center justify-center bg-black/60">
      <div className="theme-chrome bg-white border border-gray-300 rounded-lg p-6 shadow-xl max-w-md w-full mx-4">
        <h3 className="text-base font-semibold text-gray-900 mb-2">{t('settings:externalTools.disclosureTitle')}</h3>
        <p className="text-sm text-gray-700 mb-3">{t('settings:externalTools.disclosureBody', { host })}</p>
        <p className="text-sm text-gray-700">{t('settings:externalTools.disclosureApproval')}</p>
        <div className="flex gap-2 justify-end mt-5">
          <button
            type="button"
            data-testid="mcp-disclosure-cancel"
            onClick={onCancel}
            className="px-3 py-1.5 text-sm text-gray-700 hover:text-gray-900 hover:bg-gray-100 rounded transition-colors"
          >
            {t('common:actions.cancel')}
          </button>
          <button
            type="button"
            data-testid="mcp-disclosure-confirm"
            onClick={onConfirm}
            className="px-3 py-1.5 text-sm bg-primary-600 text-white rounded hover:bg-primary-500 transition-colors"
          >
            {confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

interface EditDraft {
  id: string;
  name: string;
  url: string;
  token: string;
  clearToken: boolean;
}

interface ToolRowProps {
  server: McpServerInfo;
  tool: McpToolInfo;
  onToggle: (tool: McpToolInfo) => void;
  onAskAgain: (tool: McpToolInfo) => void;
}

function ToolRow({ server, tool, onToggle, onAskAgain }: ToolRowProps) {
  const { t } = useTranslation(['settings']);
  const key = `${server.name}-${tool.name}`;
  const blocked = tool.notOfferable !== null;
  const blockedKey = NOT_OFFERABLE_KEYS[tool.notOfferable ?? ''];
  return (
    <li className="flex items-start gap-3 text-sm">
      <div className="flex-1 min-w-0">
        <code className="text-primary-600">{tool.name}</code>
        {tool.changed && (
          <span className="ml-2 px-1.5 py-0.5 text-[11px] rounded bg-amber-100 text-amber-800">
            {t('settings:externalTools.changed')}
          </span>
        )}
        {tool.alwaysAllow && (
          <>
            <span
              data-testid={`mcp-tool-always-${key}`}
              className="ml-2 px-1.5 py-0.5 text-[11px] rounded bg-primary-50 text-primary-700"
            >
              {t('settings:externalTools.alwaysAllowed')}
            </span>
            <button
              type="button"
              data-testid={`mcp-tool-ask-${key}`}
              onClick={() => onAskAgain(tool)}
              className="ml-2 text-[11px] text-gray-600 underline hover:text-gray-900"
            >
              {t('settings:externalTools.askAgain')}
            </button>
          </>
        )}
        <p className="text-xs text-gray-500 mt-0.5 break-words">{tool.description}</p>
        {blocked && <p className="text-xs text-amber-700 mt-0.5">{blockedKey ? t(blockedKey) : tool.notOfferable}</p>}
        <details data-testid={`mcp-tool-schema-${key}`} className="mt-1">
          <summary className="text-xs text-gray-500 cursor-pointer">
            {t('settings:externalTools.schema', { cost: tool.cost })}
          </summary>
          <pre className="mt-1 p-2 text-[11px] bg-gray-50 border border-gray-200 rounded overflow-auto max-h-48 text-gray-700">
            {prettySchema(tool.inputSchema)}
          </pre>
        </details>
      </div>
      <span className={blocked ? 'opacity-50' : undefined}>
        <SkillSwitch
          checked={tool.enabled}
          disabled={blocked}
          label={t('settings:externalTools.toggle', { name: tool.name })}
          testId={`mcp-tool-toggle-${key}`}
          onToggle={() => onToggle(tool)}
        />
      </span>
    </li>
  );
}

/**
 * Settings panel for external tools: the MCP servers the user registered,
 * the tools each one published at its last refresh, and which of those the
 * chat may call. Editing a server shows its stored address; the token is
 * write-only, so it starts blank and a blank field keeps what is stored.
 */
export function McpSettings() {
  const { t } = useTranslation(['common', 'settings']);
  const addLog = useLogStore((s) => s.addLog);
  const [overview, setOverview] = useState<McpOverview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  // The remote host waiting for the user to accept the privacy notice, and
  // whether the server being added or the one being edited asked for it.
  const [disclosureHost, setDisclosureHost] = useState<string | null>(null);
  const [disclosureFor, setDisclosureFor] = useState<'add' | 'edit'>('add');
  // The server being edited and what the user typed for it.
  const [editing, setEditing] = useState<EditDraft | null>(null);

  const reload = useCallback(async () => {
    try {
      setOverview(await mcpOverview());
    } catch (err) {
      const msg = errorText(err);
      setError(msg);
      addLog('error', 'ai', `Failed to list external tool servers: ${msg}`);
    }
  }, [addLog]);

  useEffect(() => {
    void reload();
  }, [reload]);

  /** Run one change, show its failure above the list, and re-read the state. */
  const run = async (what: string, change: () => Promise<unknown>) => {
    setError(null);
    setBusy(true);
    try {
      await change();
      addLog('success', 'ai', `External tools: ${what}`);
    } catch (err) {
      const msg = errorText(err);
      setError(msg);
      addLog('error', 'ai', `External tools: ${what} failed: ${msg}`);
    } finally {
      setBusy(false);
    }
    await reload();
  };

  const addServer = async (acceptedHost: string | null) => {
    setError(null);
    setBusy(true);
    try {
      await mcpAddServer({
        name: name.trim(),
        url: url.trim(),
        token: token.trim() || null,
        disclosureAcceptedHost: acceptedHost,
      });
      addLog('success', 'ai', `External tools: added server ${name.trim()}`);
      setName('');
      setUrl('');
      setToken('');
    } catch (err) {
      if (isAppErrorPayload(err) && err.code === 'mcp_disclosure_required' && acceptedHost === null) {
        setDisclosureFor('add');
        setDisclosureHost(err.params?.host ?? '');
        return;
      }
      const msg = errorText(err);
      setError(msg);
      addLog('error', 'ai', `External tools: adding the server failed: ${msg}`);
    } finally {
      setBusy(false);
    }
    await reload();
  };

  const openEdit = async (server: McpServerInfo) => {
    setError(null);
    try {
      const stored = await mcpServerUrl(server.id);
      setEditing({ id: server.id, name: server.name, url: stored ?? '', token: '', clearToken: false });
    } catch (err) {
      const msg = errorText(err);
      setError(msg);
      addLog('error', 'ai', `External tools: reading the server address failed: ${msg}`);
    }
  };

  const saveEdit = async (acceptedHost: string | null) => {
    if (!editing) return;
    setError(null);
    setBusy(true);
    try {
      await mcpEditServer({
        id: editing.id,
        name: editing.name.trim(),
        url: editing.url.trim() || null,
        token: editing.token.trim() || null,
        clearToken: editing.clearToken,
        disclosureAcceptedHost: acceptedHost,
      });
      addLog('success', 'ai', `External tools: edited server ${editing.name.trim()}`);
      setEditing(null);
    } catch (err) {
      if (isAppErrorPayload(err) && err.code === 'mcp_disclosure_required' && acceptedHost === null) {
        setDisclosureFor('edit');
        setDisclosureHost(err.params?.host ?? '');
        return;
      }
      const msg = errorText(err);
      setError(msg);
      addLog('error', 'ai', `External tools: editing the server failed: ${msg}`);
    } finally {
      setBusy(false);
    }
    await reload();
  };

  const handleConfirmDisclosure = () => {
    const host = disclosureHost;
    setDisclosureHost(null);
    void (disclosureFor === 'edit' ? saveEdit(host) : addServer(host));
  };

  const handleAskAgain = (server: McpServerInfo, tool: McpToolInfo) =>
    void run(`asking again for ${server.name}/${tool.name}`, () => mcpSetToolAlwaysAllow(server.id, tool.name, false));

  const handleToggle = (server: McpServerInfo, tool: McpToolInfo) =>
    void run(`${tool.enabled ? 'disabled' : 'enabled'} ${server.name}/${tool.name}`, () =>
      mcpSetToolEnabled(server.id, tool.name, !tool.enabled),
    );

  return (
    <SettingsPanel
      header={
        error && (
          <div
            data-testid="mcp-error"
            className="mx-6 mt-4 p-3 bg-red-50 border border-red-200 rounded text-red-700 text-sm"
          >
            {error}
          </div>
        )
      }
    >
      <section className="space-y-1">
        <p className="text-sm text-gray-700">{t('settings:externalTools.intro')}</p>
        <p className="text-xs text-gray-500">{t('settings:externalTools.smallWindows')}</p>
        {overview && (
          <p data-testid="mcp-catalog" className="text-xs text-gray-500">
            {t('settings:externalTools.catalog', { used: overview.catalogUsed, limit: overview.catalogLimit })}
          </p>
        )}
      </section>

      <section className="space-y-4">
        <h3 className="text-sm font-medium text-gray-700">{t('settings:externalTools.serversTitle')}</h3>
        {overview && overview.servers.length === 0 && (
          <p data-testid="mcp-empty" className="text-xs text-gray-500">
            {t('settings:externalTools.empty')}
          </p>
        )}
        {overview?.servers.map((server) => (
          <div key={server.id} className="border border-gray-200 rounded p-3 space-y-2">
            <div className="flex items-center gap-2">
              <div className="flex-1 min-w-0">
                <span className="text-sm font-medium text-gray-900">{server.name}</span>
                <span className="ml-2 text-xs text-gray-500 break-all">{server.host}</span>
              </div>
              <button
                type="button"
                data-testid={`mcp-refresh-${server.name}`}
                disabled={busy || !server.hasUrl}
                onClick={() => void run(`refreshed ${server.name}`, () => mcpRefreshTools(server.id))}
                className={BUTTON_CLASS}
              >
                {t('settings:externalTools.refresh')}
              </button>
              <button
                type="button"
                data-testid={`mcp-edit-${server.name}`}
                disabled={busy}
                onClick={() => void openEdit(server)}
                className={BUTTON_CLASS}
              >
                {t('settings:externalTools.edit')}
              </button>
              <button
                type="button"
                data-testid={`mcp-remove-${server.name}`}
                disabled={busy}
                onClick={() => void run(`removed ${server.name}`, () => mcpRemoveServer(server.id))}
                className={BUTTON_CLASS}
              >
                {t('settings:externalTools.remove')}
              </button>
            </div>
            {editing?.id === server.id && (
              <div data-testid="mcp-edit-form" className="space-y-2 border-t border-gray-200 pt-2">
                <h4 className="text-xs font-medium text-gray-700">
                  {t('settings:externalTools.editTitle', { name: server.name })}
                </h4>
                <label className="block text-xs text-gray-600">
                  {t('settings:externalTools.name')}
                  <input
                    data-testid="mcp-edit-name"
                    value={editing.name}
                    onChange={(e) => setEditing({ ...editing, name: e.target.value })}
                    className={INPUT_CLASS}
                  />
                </label>
                <label className="block text-xs text-gray-600">
                  {t('settings:externalTools.editUrl')}
                  <input
                    data-testid="mcp-edit-url"
                    value={editing.url}
                    onChange={(e) => setEditing({ ...editing, url: e.target.value })}
                    placeholder={t('settings:externalTools.editUrlPlaceholder')}
                    className={INPUT_CLASS}
                  />
                </label>
                <label className="block text-xs text-gray-600">
                  {t('settings:externalTools.editToken')}
                  <input
                    data-testid="mcp-edit-token"
                    type="password"
                    autoComplete="off"
                    value={editing.token}
                    onChange={(e) => setEditing({ ...editing, token: e.target.value })}
                    placeholder={t('settings:externalTools.editTokenPlaceholder')}
                    className={INPUT_CLASS}
                  />
                </label>
                {server.hasToken && (
                  <label className="flex items-center gap-2 text-xs text-gray-600">
                    <input
                      data-testid="mcp-edit-clear-token"
                      type="checkbox"
                      checked={editing.clearToken}
                      onChange={(e) => setEditing({ ...editing, clearToken: e.target.checked })}
                    />
                    {t('settings:externalTools.clearToken')}
                  </label>
                )}
                <p className="text-xs text-gray-500">{t('settings:externalTools.editHelp')}</p>
                <div className="flex gap-2">
                  <button
                    type="button"
                    data-testid="mcp-edit-save"
                    disabled={busy || !editing.name.trim()}
                    onClick={() => void saveEdit(null)}
                    className="px-3 py-1.5 text-xs rounded bg-primary-600 hover:bg-primary-500 text-white disabled:opacity-50"
                  >
                    {t('settings:externalTools.save')}
                  </button>
                  <button
                    type="button"
                    data-testid="mcp-edit-cancel"
                    disabled={busy}
                    onClick={() => setEditing(null)}
                    className={BUTTON_CLASS}
                  >
                    {t('common:actions.cancel')}
                  </button>
                </div>
              </div>
            )}
            {!server.hasUrl && <p className="text-xs text-amber-700">{t('settings:externalTools.needsReadding')}</p>}
            {server.hasUrl && !server.refreshed && (
              <p className="text-xs text-amber-700">{t('settings:externalTools.needsRefresh')}</p>
            )}
            {server.refreshed && server.tools.length === 0 && (
              <p className="text-xs text-gray-500">{t('settings:externalTools.noTools')}</p>
            )}
            <ul className="space-y-3">
              {server.tools.map((tool) => (
                <ToolRow
                  key={tool.name}
                  server={server}
                  tool={tool}
                  onToggle={(tl) => handleToggle(server, tl)}
                  onAskAgain={(tl) => handleAskAgain(server, tl)}
                />
              ))}
            </ul>
          </div>
        ))}
      </section>

      <section className="space-y-2">
        <h3 className="text-sm font-medium text-gray-700">{t('settings:externalTools.addTitle')}</h3>
        <label className="block text-xs text-gray-600">
          {t('settings:externalTools.name')}
          <input
            data-testid="mcp-name"
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t('settings:externalTools.namePlaceholder')}
            className={INPUT_CLASS}
          />
        </label>
        <label className="block text-xs text-gray-600">
          {t('settings:externalTools.url')}
          <input
            data-testid="mcp-url"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder={t('settings:externalTools.urlPlaceholder')}
            className={INPUT_CLASS}
          />
        </label>
        <label className="block text-xs text-gray-600">
          {t('settings:externalTools.token')}
          <input
            data-testid="mcp-token"
            type="password"
            autoComplete="off"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            className={INPUT_CLASS}
          />
        </label>
        <p className="text-xs text-gray-500">{t('settings:externalTools.addHelp')}</p>
        <button
          type="button"
          data-testid="mcp-add"
          disabled={busy || !name.trim() || !url.trim()}
          onClick={() => void addServer(null)}
          className="px-3 py-1.5 text-xs rounded bg-primary-600 hover:bg-primary-500 text-white disabled:opacity-50"
        >
          {t('settings:externalTools.add')}
        </button>
      </section>

      {disclosureHost !== null && (
        <HostDisclosureDialog
          host={disclosureHost}
          confirmLabel={t(
            disclosureFor === 'edit' ? 'settings:externalTools.save' : 'settings:externalTools.disclosureConfirm',
          )}
          onCancel={() => setDisclosureHost(null)}
          onConfirm={handleConfirmDisclosure}
        />
      )}
    </SettingsPanel>
  );
}
