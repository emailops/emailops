import { act } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { McpOverview, McpServerInfo, McpToolInfo, NewMcpServerInput } from '@/lib/api';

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
vi.mock('@/lib/api', () => ({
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

  it('tells the user to add again a server whose URL is gone', async () => {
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
});
