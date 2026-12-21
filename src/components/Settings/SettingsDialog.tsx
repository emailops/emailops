import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { LanguageSelect } from '@/components/shared/LanguageSelect';
import { Select } from '@/components/shared/Select';
import { useUiLanguage } from '@/i18n';
import type { SidebarDensity } from '@/lib/sidebarDensity';
import { useAiStore } from '@/stores/aiStore';
import { useOverlay } from '@/stores/overlayStore';
import type { Account, InboxLayout } from '@/types';
import { AboutSettings } from './AboutSettings';
import { AiDraftsSettings } from './AiDraftsSettings';
import { AiSearchSettings } from './AiSearchSettings';
import { AiSettings } from './AiSettings';
import { AiTranslationSettings } from './AiTranslationSettings';
import { AutoAdvanceSetting } from './AutoAdvanceSetting';
import { CalendarSettings } from './CalendarSettings';
import type { ClassificationRulePrefill } from './ClassificationSettings';
import { ClassificationSettings } from './ClassificationSettings';
import { ConversationViewSetting } from './ConversationViewSetting';
import { DataSettings } from './DataSettings';
import { DefaultSenderSetting } from './DefaultSenderSetting';
import { DocumentsSettings } from './DocumentsSettings';
import { JunkSettings } from './JunkSettings';
import { KeyboardShortcutsSetting } from './KeyboardShortcutsSetting';
import { LensesSettings } from './LensesSettings';
import { McpSettings } from './McpSettings';
import { MemorySettings } from './MemorySettings';
import { NotificationsSettings } from './NotificationsSettings';
import { PrivacySettings } from './PrivacySettings';
import { SidebarDensitySetting } from './SidebarDensitySetting';
import { SignaturesSettings } from './SignaturesSettings';
import { SkillsSettings } from './SkillsSettings';
import { TasksSettings } from './TasksSettings';
import { ThemeSetting } from './ThemeSetting';
import { UndoSendSetting } from './UndoSendSetting';
import { UndoWindowSetting } from './UndoWindowSetting';

export type SettingsTab =
  | 'appearance'
  | 'signatures'
  | 'notifications'
  | 'calendar'
  | 'ai'
  | 'classification'
  | 'junk'
  | 'tasks'
  | 'memory'
  | 'lenses'
  | 'aidrafts'
  | 'aitranslation'
  | 'aisearch'
  | 'skills'
  | 'externalTools'
  | 'documents'
  | 'privacy'
  | 'data'
  | 'about';

interface SettingsDialogProps {
  initialTab?: SettingsTab;
  activeAccountId: string | null;
  accounts?: Account[];
  currentLayout: InboxLayout;
  onChangeLayout: (layout: InboxLayout) => void;
  sidebarDensity: SidebarDensity;
  onChangeSidebarDensity: (density: SidebarDensity) => void;
  classificationPrefill?: ClassificationRulePrefill | null;
  tasksEnabled: boolean;
  onChangeTasksEnabled: (enabled: boolean) => void;
  memoriesEnabled: boolean;
  onChangeMemoriesEnabled: (enabled: boolean) => void;
  lensesEnabled: boolean;
  onChangeLensesEnabled: (enabled: boolean) => void;
  onClose: () => void;
}

// `needsAi`: the tab configures something that only exists with a model loaded,
// so it is hidden while the master AI switch is off. Junk is deliberately not
// one of them — the detector is local and model-free and scores every sync
// whether AI is on or not, so its settings must stay reachable.
type TabSpec = { id: SettingsTab; experimental?: boolean; needsAi?: boolean };

// IDs only. Labels and descriptions are pulled from i18n (`settings.tabs.*`)
// at render time so they re-render on language switch without re-mounting
// the dialog.
const ALL_TABS: TabSpec[] = [
  { id: 'appearance' },
  { id: 'signatures' },
  { id: 'notifications' },
  { id: 'calendar' },
  { id: 'ai' },
  { id: 'classification', needsAi: true },
  { id: 'junk' },
  { id: 'tasks', experimental: true, needsAi: true },
  { id: 'memory', experimental: true, needsAi: true },
  { id: 'lenses', needsAi: true },
  { id: 'aidrafts', needsAi: true },
  { id: 'aitranslation', needsAi: true },
  { id: 'aisearch', needsAi: true },
  { id: 'skills', needsAi: true },
  { id: 'externalTools', needsAi: true },
  { id: 'documents', experimental: true },
  { id: 'privacy' },
  { id: 'data' },
  { id: 'about' },
];

export function SettingsDialog({
  initialTab = 'appearance',
  activeAccountId,
  accounts = [],
  currentLayout,
  onChangeLayout,
  sidebarDensity,
  onChangeSidebarDensity,
  classificationPrefill,
  tasksEnabled,
  onChangeTasksEnabled,
  memoriesEnabled,
  onChangeMemoriesEnabled,
  lensesEnabled,
  onChangeLensesEnabled,
  onClose,
}: SettingsDialogProps) {
  const isTopOverlay = useOverlay();
  // Both AI Tasks and AI Memory are always visible in Settings now: each tab
  // owns its experimental enable toggle in its own panel. The underlying
  // sidebar visibility flags (`tasksEnabled` / `memoriesEnabled`) are still
  // wired in so the panels can drive them.
  //
  // The master AI switch (`useAiStore`) hides the tabs marked `needsAi` when
  // off. AI Backend & Models stays so the user can re-enable AI from there.
  const { t } = useTranslation(['common', 'settings']);
  const { enabled: aiEnabled } = useAiStore();
  const visibleTabs = useMemo(() => (aiEnabled ? ALL_TABS : ALL_TABS.filter((t) => !t.needsAi)), [aiEnabled]);
  const [tab, setTab] = useState<SettingsTab>(() =>
    visibleTabs.some((t) => t.id === initialTab) ? initialTab : 'appearance',
  );

  const [selectedAccountId, setSelectedAccountId] = useState<string | null>(
    () => classificationPrefill?.accountId ?? activeAccountId,
  );
  const [pendingAccountId, setPendingAccountId] = useState<string | null>(null);

  useEffect(() => {
    if (classificationPrefill?.accountId) {
      setSelectedAccountId(classificationPrefill.accountId);
      setPendingAccountId(null);
    }
  }, [classificationPrefill?.accountId]);

  // Escape closes, like every dialog built on the shared Modal: only when
  // nothing is open on top of it (a password or confirmation dialog). On the
  // document, as the app-wide handler on the window consumes the key.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented || !isTopOverlay()) return;
      e.preventDefault();
      onClose();
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [onClose, isTopOverlay]);

  const handleOverlayClick = useCallback(
    (e: React.MouseEvent) => {
      if (e.target === e.currentTarget) onClose();
    },
    [onClose],
  );

  const handleAccountChange = (newId: string) => {
    if (newId === selectedAccountId) return;
    setPendingAccountId(newId);
  };

  const confirmAccountSwitch = () => {
    if (pendingAccountId) {
      setSelectedAccountId(pendingAccountId);
      setPendingAccountId(null);
    }
  };

  const cancelAccountSwitch = () => {
    setPendingAccountId(null);
  };

  const effectiveAccountId = selectedAccountId;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60" onClick={handleOverlayClick}>
      <div className="theme-chrome bg-white border border-gray-200 rounded-lg w-full max-w-5xl h-[85vh] shadow-xl flex overflow-hidden">
        {/* Tab rail */}
        <aside className="w-56 flex-shrink-0 border-r border-gray-200 bg-gray-50 py-4 flex flex-col">
          <div className="px-4 pb-3 mb-1 border-b border-gray-200">
            <h2 className="text-sm font-semibold text-gray-900">{t('settings:title')}</h2>
          </div>
          <nav className="flex-1 overflow-y-auto">
            {visibleTabs.map((spec) => (
              <button
                key={spec.id}
                onClick={() => setTab(spec.id)}
                className={`w-full text-left px-4 py-3 border-l-2 transition-colors ${
                  tab === spec.id
                    ? 'border-primary-500 bg-primary-50 text-primary-700'
                    : 'border-transparent text-gray-500 hover:text-gray-800 hover:bg-gray-100'
                }`}
              >
                <div className="flex items-center gap-2">
                  <span className="text-sm font-medium">{t(`settings:tabs.${spec.id}` as const)}</span>
                  {spec.experimental && (
                    <span className="px-1 py-0.5 rounded text-[9px] font-semibold uppercase tracking-wider bg-amber-50 text-amber-700 border border-amber-200">
                      {t('settings:dialog.experimental')}
                    </span>
                  )}
                </div>
                <div className="text-xs opacity-70 mt-0.5">{t(`settings:tabs.${spec.id}Desc` as const)}</div>
              </button>
            ))}
          </nav>
          <div className="px-4 pt-3 mt-1 border-t border-gray-200">
            <button
              onClick={onClose}
              className="w-full px-3 py-2 text-sm text-gray-700 hover:text-gray-900 hover:bg-gray-100 rounded transition-colors"
            >
              {t('common:actions.close')}
            </button>
          </div>
        </aside>

        {/* Active panel */}
        <div className="flex-1 min-w-0 min-h-0 flex flex-col">
          {/* Header with account selector and close button */}
          <div className="flex items-center justify-between px-4 py-2 border-b border-gray-200 flex-shrink-0">
            {accounts.length > 1 &&
            (tab === 'classification' || tab === 'tasks' || tab === 'memory' || tab === 'aisearch') ? (
              <Select
                value={selectedAccountId ?? ''}
                options={accounts.map((a) => ({ value: a.id, label: a.email }))}
                onChange={handleAccountChange}
                ariaLabel="Account"
                size="xs"
              />
            ) : (
              <div />
            )}
            <button
              onClick={onClose}
              className="p-1 text-gray-500 hover:text-gray-900 hover:bg-gray-100 rounded transition-colors"
              title={t('settings:dialog.closeTitle')}
            >
              <svg className="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" />
              </svg>
            </button>
          </div>

          {tab === 'appearance' && (
            <AppearancePanel
              currentLayout={currentLayout}
              onChangeLayout={onChangeLayout}
              sidebarDensity={sidebarDensity}
              onChangeSidebarDensity={onChangeSidebarDensity}
            />
          )}
          {tab === 'signatures' && <SignaturesSettings accounts={accounts} />}
          {tab === 'notifications' && <NotificationsSettings accounts={accounts} />}
          {tab === 'calendar' && <CalendarSettings />}
          {tab === 'ai' && <AiSettings />}
          {tab === 'classification' && (
            <ClassificationSettings activeAccountId={effectiveAccountId} prefill={classificationPrefill ?? null} />
          )}
          {/* No account prop: the panel reports on every connected mailbox, not
              on whichever one the rest of the app has selected. */}
          {tab === 'junk' && <JunkSettings />}
          {tab === 'tasks' && (
            <TasksSettings
              activeAccountId={effectiveAccountId}
              experimentalEnabled={tasksEnabled}
              onChangeExperimentalEnabled={onChangeTasksEnabled}
            />
          )}
          {tab === 'memory' && (
            <MemorySettings
              activeAccountId={effectiveAccountId}
              experimentalEnabled={memoriesEnabled}
              onChangeExperimentalEnabled={onChangeMemoriesEnabled}
            />
          )}
          {tab === 'lenses' && <LensesSettings enabled={lensesEnabled} onChangeEnabled={onChangeLensesEnabled} />}
          {tab === 'aidrafts' && <AiDraftsSettings />}
          {tab === 'aitranslation' && <AiTranslationSettings />}
          {tab === 'aisearch' && <AiSearchSettings activeAccountId={effectiveAccountId} />}
          {tab === 'skills' && <SkillsSettings />}
          {tab === 'externalTools' && <McpSettings />}
          {tab === 'documents' && <DocumentsSettings />}
          {tab === 'privacy' && <PrivacySettings />}
          {tab === 'data' && <DataSettings />}
          {tab === 'about' && <AboutSettings />}
        </div>
      </div>

      {/* Account switch confirmation dialog */}
      {pendingAccountId && (
        <div className="fixed inset-0 z-60 flex items-center justify-center bg-black/40">
          <div className="theme-chrome bg-white border border-gray-300 rounded-lg p-5 shadow-xl max-w-sm w-full mx-4">
            <h3 className="text-sm font-semibold text-gray-900 mb-2">{t('settings:dialog.switchAccountTitle')}</h3>
            <p className="text-xs text-gray-500 mb-4">{t('settings:dialog.switchAccountConfirm')}</p>
            <div className="flex gap-2 justify-end">
              <button
                onClick={cancelAccountSwitch}
                className="px-3 py-1.5 text-sm text-gray-700 hover:text-gray-900 hover:bg-gray-100 rounded transition-colors"
              >
                {t('common:actions.cancel')}
              </button>
              <button
                onClick={confirmAccountSwitch}
                className="px-3 py-1.5 text-sm bg-primary-600 text-white rounded hover:bg-primary-500 transition-colors"
              >
                {t('settings:dialog.switchAction')}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

function AppearancePanel({
  currentLayout,
  onChangeLayout,
  sidebarDensity,
  onChangeSidebarDensity,
}: {
  currentLayout: InboxLayout;
  onChangeLayout: (layout: InboxLayout) => void;
  sidebarDensity: SidebarDensity;
  onChangeSidebarDensity: (density: SidebarDensity) => void;
}) {
  const { t } = useTranslation(['common', 'settings']);
  const { language, setLanguage, isLoading: isLanguageLoading } = useUiLanguage();

  return (
    <div className="flex-1 overflow-y-auto px-6 py-5 space-y-6">
      <section>
        <h3 className="text-sm font-semibold text-gray-700 mb-3">{t('settings:appearance.language')}</h3>
        <p className="text-xs text-gray-500 mb-2">{t('settings:appearance.languageHelp')}</p>
        <LanguageSelect
          ariaLabel={t('settings:appearance.language')}
          value={language}
          disabled={isLanguageLoading}
          // Fire-and-forget — `useUiLanguage` handles errors internally and
          // the dropdown re-reads from i18n state on next render.
          onChange={(next) => void setLanguage(next)}
        />
      </section>
      <ThemeSetting />
      <section>
        <h3 className="text-sm font-semibold text-gray-700 mb-3">{t('settings:appearance.layout')}</h3>
        <div className="grid grid-cols-2 gap-3">
          <LayoutOption
            selected={currentLayout === 'split'}
            onClick={() => onChangeLayout('split')}
            label={t('settings:appearance.layoutSplitLabel')}
            description={t('settings:appearance.layoutSplitDesc')}
            icon={<SplitLayoutIcon />}
          />
          <LayoutOption
            selected={currentLayout === 'full-width'}
            onClick={() => onChangeLayout('full-width')}
            label={t('settings:appearance.layoutFullWidthLabel')}
            description={t('settings:appearance.layoutFullWidthDesc')}
            icon={<FullWidthLayoutIcon />}
          />
        </div>
      </section>
      <ConversationViewSetting />
      <SidebarDensitySetting value={sidebarDensity} onChange={onChangeSidebarDensity} />
      <DefaultSenderSetting />
      <UndoSendSetting />
      <UndoWindowSetting />
      <AutoAdvanceSetting />
      <KeyboardShortcutsSetting />
    </div>
  );
}

function LayoutOption({
  selected,
  onClick,
  label,
  description,
  icon,
}: {
  selected: boolean;
  onClick: () => void;
  label: string;
  description: string;
  icon: React.ReactNode;
}) {
  return (
    <button
      onClick={onClick}
      className={`flex flex-col items-center gap-3 p-4 rounded-lg border-2 text-left transition-colors ${
        selected ? 'border-primary-500 bg-primary-50' : 'border-gray-200 bg-white hover:border-gray-400'
      }`}
    >
      <div className={`w-full ${selected ? 'text-primary-600' : 'text-gray-500'}`}>{icon}</div>
      <div className="w-full">
        <div className={`text-sm font-medium ${selected ? 'text-gray-900' : 'text-gray-700'}`}>{label}</div>
        <div className="text-xs text-gray-500 mt-0.5">{description}</div>
      </div>
    </button>
  );
}

function SplitLayoutIcon() {
  return (
    <svg viewBox="0 0 80 50" className="w-full h-10" fill="none">
      <rect x="1" y="1" width="78" height="48" rx="3" stroke="currentColor" strokeWidth="1.5" />
      <line x1="32" y1="1" x2="32" y2="49" stroke="currentColor" strokeWidth="1.5" />
      <rect x="5" y="7" width="22" height="3" rx="1" fill="currentColor" opacity="0.5" />
      <rect x="5" y="14" width="22" height="3" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="5" y="21" width="22" height="3" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="5" y="28" width="22" height="3" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="36" y="7" width="38" height="3" rx="1" fill="currentColor" opacity="0.6" />
      <rect x="36" y="14" width="32" height="2" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="36" y="19" width="35" height="2" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="36" y="24" width="28" height="2" rx="1" fill="currentColor" opacity="0.3" />
    </svg>
  );
}

function FullWidthLayoutIcon() {
  return (
    <svg viewBox="0 0 80 50" className="w-full h-10" fill="none">
      <rect x="1" y="1" width="78" height="48" rx="3" stroke="currentColor" strokeWidth="1.5" />
      <rect x="5" y="7" width="70" height="5" rx="1" fill="currentColor" opacity="0.5" />
      <rect x="5" y="16" width="70" height="5" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="5" y="25" width="70" height="5" rx="1" fill="currentColor" opacity="0.3" />
      <rect x="5" y="34" width="70" height="5" rx="1" fill="currentColor" opacity="0.3" />
    </svg>
  );
}
