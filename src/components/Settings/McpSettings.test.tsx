import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { EditMcpServerInput, McpOverview, McpServerInfo, McpToolInfo, NewMcpServerInput } from '@/lib/api';

vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (key: string, params?: Record<string, unknown>) => (params ? `${key}:${JSON.stringify(params)}` : key),
  }),
}));

const addLog = vi.fn();
vi.mock('@/stores/logStore', () => ({
  useLogStore: (selector: (s: { addLog: typeof addLog }) => unknown) => selector({ addLog }),
}));

vi.mock('@/stores/overlayStore', () => ({ useOverlay: () => true }));

const mcpOverview = vi.fn<() => Promise<McpOverview>>();
const mcpAddServer = vi.fn<(input: NewMcpServerInput) => Promise<McpServerInfo>>();
const mcpRemoveServer = vi.fn<(id: string) => Promise<void>>();
const mcpRefreshTools = vi.fn<(id: string) => Promise<McpServerInfo>>();
const mcpSetToolEnabled = vi.fn<(serverId: string, name: string, enabled: boolean) => Promise<void>>();
const mcpEditServer = vi.fn<(input: EditMcpServerInput) => Promise<McpServerInfo>>();
const mcpSetToolAlwaysAllow = vi.fn<(serverId: string, name: string, always: boolean) => Promise<void>>();
const mcpServerUrl = vi.fn<(id: string) => Promise<string | null>>();
vi.mock('@/lib/api', () => ({
  mcpServerUrl: (id: string) => mcpServerUrl(id),
  mcpEditServer: (input: EditMcpServerInput) => mcpEditServer(input),
  mcpSetToolAlwaysAllow: (s: string, n: string, a: boolean) => mcpSetToolAlwaysAllow(s, n, a),
  mcpOverview: () => mcpOverview(),
  mcpAddServer: (input: NewMcpServerInput) => mcpAddServer(input),
  mcpRemoveServer: (id: string) => mcpRemoveServer(id),
  mcpRefreshTools: (id: string) => mcpRefreshTools(id),
  mcpSetToolEnabled: (s: string, n: string, e: boolean) => mcpSetToolEnabled(s, n, e),
}));

vi.mock('@/lib/errors', () => ({
  errorText: (e: unknown) =>
    typeof e === 'object' && e !== null && 'code' in e ? `translated:${(e as { code: string }).code}` : String(e),
  isAppErrorPayload: (e: unknown) => typeof e === 'object' && e !== null && 'code' in e,
}));

import { McpSettings } from './McpSettings';

const tool = (over: Partial<McpToolInfo> = {}): McpToolInfo => ({
  name: 'search_notes',
  description: 'Searches the notes.',
  inputSchema: '{"type":"object","properties":{"query":{"type":"string"}}}',
  enabled: false,
  changed: false,
  alwaysAllow: false,
  notOfferable: null,
  cost: 120,
  ...over,
});

const server = (over: Partial<McpServerInfo> = {}): McpServerInfo => ({
  id: 'srv-1',
  name: 'notes',
  host: 'tools.example.com',
  hasUrl: true,
  hasToken: false,
  refreshed: true,
  tools: [tool()],
  ...over,
});

const overview = (servers: McpServerInfo[]): McpOverview => ({ servers, catalogUsed: 0, catalogLimit: 4000 });

let container: HTMLDivElement;
let root: Root;

async function render() {
  await act(async () => {
    root.render(<McpSettings />);
  });
}

beforeEach(() => {
  container = document.createElement('div');
  document.body.appendChild(container);
  root = createRoot(container);
  vi.clearAllMocks();
  mcpOverview.mockResolvedValue(overview([]));
  mcpServerUrl.mockResolvedValue(null);
});

afterEach(() => {
  act(() => root.unmount());
  container.remove();
});

const q = (id: string) => container.querySelector<HTMLElement>(`[data-testid="${id}"]`);

async function click(el: HTMLElement | null) {
  expect(el).not.toBeNull();
  await act(async () => {
    el?.click();
  });
}

async function type(id: string, value: string) {
  const input = q(id) as HTMLInputElement;
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  await act(async () => {
    setter?.call(input, value);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });
}

async function fillForm(url: string) {
  await type('mcp-name', 'notes');
  await type('mcp-url', url);
  await type('mcp-token', 'placeholder-token');
}

describe('McpSettings', () => {
  it('says there are no servers when the list is empty', async () => {
    await render();

    expect(q('mcp-empty')).not.toBeNull();
    expect(q('mcp-catalog')?.textContent).toContain('"used":0');
  });

  it('adds a local server with what the user typed and clears the form', async () => {
    mcpAddServer.mockResolvedValue(server());
    await render();
    await fillForm('http://127.0.0.1:8123/mcp');

    await click(q('mcp-add'));

    expect(mcpAddServer).toHaveBeenCalledWith({
      name: 'notes',
      url: 'http://127.0.0.1:8123/mcp',
      token: 'placeholder-token',
      disclosureAcceptedHost: null,
    });
    expect((q('mcp-url') as HTMLInputElement).value).toBe('');
    expect((q('mcp-token') as HTMLInputElement).value).toBe('');
  });

  it('asks to confirm a remote host and sends the server again once accepted', async () => {
    mcpAddServer
      .mockRejectedValueOnce({ code: 'mcp_disclosure_required', params: { host: 'tools.example.com' }, message: '' })
      .mockResolvedValueOnce(server());
    await render();
    await fillForm('https://tools.example.com/mcp');

    await click(q('mcp-add'));
    expect(q('mcp-disclosure')?.textContent).toContain('tools.example.com');
    expect(q('mcp-error')).toBeNull();
    await click(q('mcp-disclosure-confirm'));

    expect(mcpAddServer).toHaveBeenLastCalledWith({
      name: 'notes',
      url: 'https://tools.example.com/mcp',
      token: 'placeholder-token',
      disclosureAcceptedHost: 'tools.example.com',
    });
    expect(q('mcp-disclosure')).toBeNull();
  });

  it('adds nothing when the user cancels the host confirmation', async () => {
    mcpAddServer.mockRejectedValueOnce({
      code: 'mcp_disclosure_required',
      params: { host: 'tools.example.com' },
      message: '',
    });
    await render();
    await fillForm('https://tools.example.com/mcp');
    await click(q('mcp-add'));

    await click(q('mcp-disclosure-cancel'));

    expect(mcpAddServer).toHaveBeenCalledTimes(1);
    expect(q('mcp-disclosure')).toBeNull();
  });

  it('switches a tool on through the wrapper and reloads', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    mcpSetToolEnabled.mockResolvedValue();
    await render();

    await click(q('mcp-tool-toggle-notes-search_notes'));

    expect(mcpSetToolEnabled).toHaveBeenCalledWith('srv-1', 'search_notes', true);
    expect(mcpOverview).toHaveBeenCalledTimes(2);
  });

  it('shows a full catalogue error above the scrolling list', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    mcpSetToolEnabled.mockRejectedValue({ code: 'mcp_catalog_full', params: {}, message: '' });
    await render();

    await click(q('mcp-tool-toggle-notes-search_notes'));

    const banner = q('mcp-error');
    expect(banner?.textContent).toBe('translated:mcp_catalog_full');
    const scroller = container.querySelector('.overflow-y-auto');
    expect(scroller?.contains(banner)).toBe(false);
  });

  it('disables the switch of a tool that cannot be offered and says why', async () => {
    mcpOverview.mockResolvedValue(overview([server({ tools: [tool({ notOfferable: 'unsupported_schema' })] })]));
    await render();

    const toggle = q('mcp-tool-toggle-notes-search_notes') as HTMLButtonElement;

    expect(toggle.disabled).toBe(true);
    expect(container.textContent).toContain('settings:externalTools.notOfferable.unsupported_schema');
  });

  it('marks a tool whose text changed since it was switched on', async () => {
    mcpOverview.mockResolvedValue(overview([server({ tools: [tool({ changed: true })] })]));
    await render();

    expect(container.textContent).toContain('settings:externalTools.changed');
  });

  it('shows the stored schema, indented, inside a collapsed block', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    await render();

    const details = q('mcp-tool-schema-notes-search_notes');

    expect(details?.tagName).toBe('DETAILS');
    expect(details?.querySelector('pre')?.textContent).toContain('"query": {');
  });

  it('tells the user to fetch the tools of a server never refreshed, and fetches them', async () => {
    mcpOverview.mockResolvedValue(overview([server({ refreshed: false, tools: [] })]));
    mcpRefreshTools.mockResolvedValue(server());
    await render();
    expect(container.textContent).toContain('settings:externalTools.needsRefresh');

    await click(q('mcp-refresh-notes'));

    expect(mcpRefreshTools).toHaveBeenCalledWith('srv-1');
  });

  it('tells the user to edit a server whose URL is gone', async () => {
    mcpOverview.mockResolvedValue(overview([server({ hasUrl: false })]));
    await render();

    expect(container.textContent).toContain('settings:externalTools.needsReadding');
  });

  it('removes a server through the wrapper', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    mcpRemoveServer.mockResolvedValue();
    await render();

    await click(q('mcp-remove-notes'));

    expect(mcpRemoveServer).toHaveBeenCalledWith('srv-1');
  });

  it('shows the stored address when editing, and a rename sends it back unchanged', async () => {
    mcpOverview.mockResolvedValue(overview([server({ hasToken: true })]));
    mcpServerUrl.mockResolvedValue('https://tools.example.com/mcp');
    mcpEditServer.mockResolvedValue(server({ name: 'journal' }));
    await render();

    await click(q('mcp-edit-notes'));
    expect(mcpServerUrl).toHaveBeenCalledWith('srv-1');
    expect((q('mcp-edit-name') as HTMLInputElement).value).toBe('notes');
    expect((q('mcp-edit-url') as HTMLInputElement).value).toBe('https://tools.example.com/mcp');
    expect((q('mcp-edit-token') as HTMLInputElement).value).toBe('');
    await type('mcp-edit-name', 'journal');
    await click(q('mcp-edit-save'));

    expect(mcpEditServer).toHaveBeenCalledWith({
      id: 'srv-1',
      name: 'journal',
      url: 'https://tools.example.com/mcp',
      token: null,
      clearToken: false,
      disclosureAcceptedHost: null,
    });
    expect(q('mcp-edit-form')).toBeNull();
  });

  it('opens the edit form with a blank address when the stored one is gone', async () => {
    mcpOverview.mockResolvedValue(overview([server({ hasUrl: false })]));
    mcpServerUrl.mockResolvedValue(null);
    await render();

    await click(q('mcp-edit-notes'));

    expect((q('mcp-edit-url') as HTMLInputElement).value).toBe('');
  });

  it('shows why and keeps the form closed when the address cannot be read', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    mcpServerUrl.mockRejectedValue({ code: 'keychain' });
    await render();

    await click(q('mcp-edit-notes'));

    expect(q('mcp-error')?.textContent).toBe('translated:keychain');
    expect(q('mcp-edit-form')).toBeNull();
  });

  it('sends a new URL and token, and can ask to forget the stored token', async () => {
    mcpOverview.mockResolvedValue(overview([server({ hasToken: true })]));
    mcpEditServer.mockResolvedValue(server());
    await render();

    await click(q('mcp-edit-notes'));
    await type('mcp-edit-url', 'http://127.0.0.1:9000/mcp');
    await click(q('mcp-edit-clear-token'));
    await click(q('mcp-edit-save'));

    expect(mcpEditServer).toHaveBeenCalledWith(
      expect.objectContaining({ url: 'http://127.0.0.1:9000/mcp', token: null, clearToken: true }),
    );
  });

  it('offers to forget a token only when one is stored', async () => {
    mcpOverview.mockResolvedValue(overview([server({ hasToken: false })]));
    await render();

    await click(q('mcp-edit-notes'));

    expect(q('mcp-edit-clear-token')).toBeNull();
  });

  it('asks to confirm a new remote host before saving an edit', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    mcpEditServer
      .mockRejectedValueOnce({ code: 'mcp_disclosure_required', params: { host: 'other.example.com' }, message: '' })
      .mockResolvedValueOnce(server());
    await render();

    await click(q('mcp-edit-notes'));
    await type('mcp-edit-url', 'https://other.example.com/mcp');
    await click(q('mcp-edit-save'));
    expect(q('mcp-disclosure')?.textContent).toContain('other.example.com');
    expect(q('mcp-edit-form')).not.toBeNull();
    await click(q('mcp-disclosure-confirm'));

    expect(mcpEditServer).toHaveBeenLastCalledWith(
      expect.objectContaining({ url: 'https://other.example.com/mcp', disclosureAcceptedHost: 'other.example.com' }),
    );
    expect(q('mcp-edit-form')).toBeNull();
  });

  it('keeps the edit form open and shows why when the edit is refused', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    mcpEditServer.mockRejectedValue({ code: 'mcp_name_taken', message: '' });
    await render();

    await click(q('mcp-edit-notes'));
    await click(q('mcp-edit-save'));

    expect(q('mcp-error')?.textContent).toBe('translated:mcp_name_taken');
    expect(q('mcp-edit-form')).not.toBeNull();
  });

  it('closes the edit form without saving on cancel', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    await render();

    await click(q('mcp-edit-notes'));
    await click(q('mcp-edit-cancel'));

    expect(q('mcp-edit-form')).toBeNull();
    expect(mcpEditServer).not.toHaveBeenCalled();
  });

  it('marks a tool that is always allowed and goes back to asking on request', async () => {
    mcpOverview.mockResolvedValue(overview([server({ tools: [tool({ enabled: true, alwaysAllow: true })] })]));
    mcpSetToolAlwaysAllow.mockResolvedValue();
    await render();

    expect(q('mcp-tool-always-notes-search_notes')).not.toBeNull();
    await click(q('mcp-tool-ask-notes-search_notes'));

    expect(mcpSetToolAlwaysAllow).toHaveBeenCalledWith('srv-1', 'search_notes', false);
  });

  it('shows no always-allowed mark on a tool that asks every time', async () => {
    mcpOverview.mockResolvedValue(overview([server()]));
    await render();

    expect(q('mcp-tool-always-notes-search_notes')).toBeNull();
  });
});
