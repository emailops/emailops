import { listen } from '@tauri-apps/api/event';
import { open as openExternal } from '@tauri-apps/plugin-shell';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { AddImapAccountModal } from '@/components/AddImapAccountModal';
import { AttachmentList } from '@/components/Attachments/AttachmentList';
import { AttachmentToolbar } from '@/components/Attachments/AttachmentToolbar';
import { AttachmentViewer } from '@/components/Attachments/AttachmentViewer';
import type { RuleFormPrefill } from '@/components/Attachments/RuleManagementModal';
import { RuleManagementModal } from '@/components/Attachments/RuleManagementModal';
import { CalendarPanel } from '@/components/Calendar/CalendarPanel';
import { CalendarView } from '@/components/Calendar/CalendarView';
import { MeetingReminderBanner } from '@/components/Calendar/MeetingReminderBanner';
import { ChatPanel } from '@/components/Chat/ChatPanel';
import { ChatView } from '@/components/Chat/ChatView';
import { ResearchExitDialog } from '@/components/Chat/ResearchExitDialog';
import { ComposeModal } from '@/components/ComposeModal';
import { ContactsView } from '@/components/Contacts/ContactsView';
import { ReleaseNotesDialog } from '@/components/common/ReleaseNotesDialog';
import { ShortcutHelpModal } from '@/components/common/ShortcutHelpModal';
import { ToastHost } from '@/components/common/ToastHost';
import { Dashboard } from '@/components/Dashboard/Dashboard';
import { DocumentsView } from '@/components/Documents/DocumentsView';
import { DraftsView } from '@/components/DraftsView';
import { ReadingPane } from '@/components/EmailView/ReadingPane';
import { ErrorBanner } from '@/components/ErrorBanner/ErrorBanner';
import type { RulePrefill } from '@/components/Inbox/EmailRow';
import { Inbox } from '@/components/Inbox/Inbox';
import { VirtualCategoriesModal } from '@/components/Inbox/VirtualCategoriesModal';
import { LensesView } from '@/components/Lenses/LensesView';
import { LockGate } from '@/components/LockGate';
import { LogPanel } from '@/components/LogPanel/LogPanel';
import { MemoryView } from '@/components/Memory/MemoryView';
import { OfflineBanner } from '@/components/OfflineBanner';
import { OnboardingWizard } from '@/components/Onboarding/OnboardingWizard';
import { RightDock } from '@/components/RightDock/RightDock';
import { RightDockRail } from '@/components/RightDock/RightDockRail';
import { ScheduledView } from '@/components/ScheduledView';
import { SearchBar } from '@/components/Search/SearchBar';
import type { ClassificationRulePrefill } from '@/components/Settings/ClassificationSettings';
import { SettingsDialog, type SettingsTab } from '@/components/Settings/SettingsDialog';
import { AccountSettingsDialog } from '@/components/Sidebar/AccountSettingsDialog';
import { AddAccountModal } from '@/components/Sidebar/AddAccountModal';
import type { ViewMode } from '@/components/Sidebar/Sidebar';
import { Sidebar } from '@/components/Sidebar/Sidebar';
import { SkillsView } from '@/components/Skills/SkillsView';
import { ColumnResizeHandle } from '@/components/shared/ColumnResizeHandle';
import { SenderDialogs } from '@/components/shared/SenderDialogs';
import { UnifiedScopeBar } from '@/components/shared/UnifiedScopeBar';
import { TagBoardView } from '@/components/TagBoard/TagBoardView';
import { TasksPanel } from '@/components/Tasks/TasksPanel';
import { useAccounts } from '@/hooks/useAccounts';
import { useAttachments } from '@/hooks/useAttachments';
import { useChatModelStatusFeed } from '@/hooks/useChatModelStatusFeed';
import { useColumnSpace } from '@/hooks/useColumnSpace';
import { useEmails } from '@/hooks/useEmails';
import { useGlobalShortcuts } from '@/hooks/useGlobalShortcuts';
import { useInboxActiveTab } from '@/hooks/useInboxActiveTab';
import { useInboxTabUnreadCounts } from '@/hooks/useInboxTabUnreadCounts';
import { useMailtoRequests } from '@/hooks/useMailtoRequests';
import { usePersistedPref } from '@/hooks/usePersistedPref';
import { useSmartFilters } from '@/hooks/useSmartFilters';
import { i18n } from '@/i18n';
import type { ChatToolApprovalClosedEvent, OutboxUpdated } from '@/lib/api';
import * as api from '@/lib/api';
import { sanitizeAvailableUpdate, type UpdateAvailablePayload } from '@/lib/appUpdate';
import { onBeforeLock } from '@/lib/beforeLock';
import { DEFAULT_CATEGORIES, VALID_CATEGORIES } from '@/lib/categories';
import { deriveChatContext } from '@/lib/chatContext';
import { type ChatToolEffectPayload, handleChatToolEffect } from '@/lib/chatToolEffects';
import { accountColorClass } from '@/lib/colors';
import { fitColumns, LIST_COLUMN, parseWidth, readingAreaRoom, SIDEBAR_COLUMN } from '@/lib/columnResize';
import { buildPaletteItems, type PaletteTarget } from '@/lib/commandPalette';
import { plainTextToHtml, plainTextToParagraphsHtml } from '@/lib/composeHtml';
import { newMessageAccountId } from '@/lib/composeSender';
import { freshDraftToOpen } from '@/lib/draftOpen';
import type { ParsedMailto } from '@/lib/emailFormatting';
import { errorText } from '@/lib/errors';
import { buildFeedbackEmail, type FeedbackType } from '@/lib/feedback';
import { appendFilterToken, filterToken } from '@/lib/filterQuery';
import { showGpuRuntimeNotice } from '@/lib/gpuRuntimeNotice';
import {
  buildInboxQueryFilter,
  inboxShowsProviderTabs,
  resolveActiveInboxTab,
  resolveVisibleProviderCategories,
  shouldRefetchOnClassificationComplete,
  virtualCategoriesForScope,
} from '@/lib/inboxCategories';
import { mailboxTitle } from '@/lib/mailboxTitle';
import { decideOnboarding, firstStep, type WizardStep, writeUndecided } from '@/lib/onboarding';
import { restoredBodyHtml } from '@/lib/outbox';
import { createThrottle } from '@/lib/refreshScheduling';
import { parseRightDockContent, type RightDockContent, railButtons, rightDockMode } from '@/lib/rightDockLayout';
import { DEFAULT_SIDEBAR_DENSITY, isSidebarDensity, type SidebarDensity } from '@/lib/sidebarDensity';
import { createStreamBatcher } from '@/lib/streamBatcher';
import {
  isTagBoardDensity,
  isTagBoardSavedRange,
  isTagBoardType,
  type TagBoardDensity,
  type TagBoardSavedRange,
  type TagBoardType,
} from '@/lib/tagBoard';
import {
  baseViewToken,
  isEmailListView,
  planAccountSwitchView,
  planViewChange,
  showsReadingPane,
  viewModeToMailbox,
} from '@/lib/viewNavigation';
import {
  ALL_ACCOUNTS_ID,
  isUnifiedMode,
  planChatAccountChange,
  planSignInAgain,
  selectAccountById,
  syncStoredMail,
  useAccountStore,
} from '@/stores/accountStore';
import { useAiStore } from '@/stores/aiStore';
import { isAllChecked } from '@/stores/attachmentStore';
import { useAutoAdvanceStore } from '@/stores/autoAdvanceStore';
import { calendarEnabledAccounts, useCalendarIntegrationStore } from '@/stores/calendarIntegrationStore';
import { useChatStore } from '@/stores/chatStore';
import { useConnectivityStore } from '@/stores/connectivityStore';
import { useConversationViewStore } from '@/stores/conversationViewStore';
import { useDefaultSenderStore } from '@/stores/defaultSenderStore';
import { pendingThreadActions, useEmailStore } from '@/stores/emailStore';
import {
  useHelpDocsEnabledStore,
  useLensesEnabledStore,
  useMemoryEnabledStore,
  useSharedDocsEnabledStore,
  useSkillsEnabledStore,
  useTasksEnabledStore,
  useTranslationEnabledStore,
} from '@/stores/featureToggleStore';
import { useFilterStore } from '@/stores/filterStore';
import { useFolderStore } from '@/stores/folderStore';
import { useFormFillStore } from '@/stores/formFillStore';
import { useJunkStore } from '@/stores/junkStore';
import { useLensStore } from '@/stores/lensStore';
import type { LogLevel, LogSource } from '@/stores/logStore';
import { useLogStore } from '@/stores/logStore';
import { useMemoryStore } from '@/stores/memoryStore';
import { useOutboxStore } from '@/stores/outboxStore';
import { useOverlay } from '@/stores/overlayStore';
import { useReminderStore } from '@/stores/reminderStore';
import { useSharedDocsStore } from '@/stores/sharedDocsStore';
import { useShortcutStore } from '@/stores/shortcutStore';
import { type ClassifiedTags, mergeClassifiedTags, useTagStore } from '@/stores/tagStore';
import { useToastStore } from '@/stores/toastStore';
import { initTranslationListeners } from '@/stores/translationStore';
import { useUndoWindowStore } from '@/stores/undoWindowStore';
import { type UpdateToastHost, useUpdateStore } from '@/stores/updateStore';
import { useViewContextStore } from '@/stores/viewContextStore';
import { useVirtualCategoryStore } from '@/stores/virtualCategoryStore';
import type {
  ActiveFilter,
  Attachment,
  CalendarEvent,
  ChatPhaseEvent,
  ChatRenamedEvent,
  ChatResearchProgressEvent,
  ChatSourcesEvent,
  ChatStreamEvent,
  ChatTraceEvent,
  Email,
  EmailCategory,
  InboxLayout,
  InboxTabKey,
  LensRow,
  TagCriterion,
} from '@/types';

/** At most one list refetch per window while sync batches stream in; the
 *  completion event flushes the last one. */
const SYNC_BATCH_REFETCH_INTERVAL_MS = 1500;

const LOG_LEVELS: LogLevel[] = ['info', 'warn', 'error', 'debug', 'success'];
const LOG_SOURCES: LogSource[] = [
  'sync',
  'ai',
  'search',
  'account',
  'system',
  'embeddings',
  'attachments',
  'chat',
  'lens',
];

function isLogLevel(value: string): value is LogLevel {
  return LOG_LEVELS.includes(value as LogLevel);
}

function isLogSource(value: string): value is LogSource {
  return LOG_SOURCES.includes(value as LogSource);
}

/** How often a snoozed update toast is re-checked; the 24-hour snooze itself
 *  lives in `shouldShowUpdateToast`. */
const UPDATE_REMINDER_CHECK_MS = 3_600_000;

function nowSecs(): number {
  return Math.floor(Date.now() / 1000);
}

/** Where the update store shows its toast. The i18n singleton resolves the
 *  message in the current language at show time. */
const UPDATE_TOAST_HOST: UpdateToastHost = {
  addToast: (toast) => useToastStore.getState().addToast(toast),
  isToastOpen: (id) => useToastStore.getState().toasts.some((t) => t.id === id),
  t: (key, opts) => i18n.t(key, opts ?? {}),
  openUrl: (url) => {
    void openExternal(url).catch((err) => {
      useLogStore.getState().addLog('error', 'system', `Failed to open release page: ${errorText(err)}`);
    });
  },
};

function App() {
  // An archive/delete still inside its undo window is sent before the page
  // goes away (reload, window close where the webview fires it). A quit that
  // skips the event drops the action: it simply never happened.
  useEffect(() => {
    const flush = () => void pendingThreadActions.flushAll();
    window.addEventListener('beforeunload', flush);
    // Locking refuses every command, so it waits for them too.
    const stop = onBeforeLock(() => pendingThreadActions.flushAll());
    return () => {
      window.removeEventListener('beforeunload', flush);
      stop();
    };
  }, []);

  return (
    <LockGate>
      <AppInner />
    </LockGate>
  );
}

function AppInner() {
  const { t } = useTranslation(['common', 'modal', 'sidebar']);
  const { enabled: aiEnabled, refresh: refreshAi } = useAiStore();
  // Whether the chat model is downloaded, for the chat notice and status bar.
  useChatModelStatusFeed();
  // Onboarding: shown when the `onboarding_completed` preference is missing.
  // `null` = still loading the preference; we render nothing AI-conditional
  // until we know, otherwise the empty inbox flashes behind the wizard.
  const [onboardingCompleted, setOnboardingCompleted] = useState<boolean | null>(null);
  const [wizardStep, setWizardStep] = useState<WizardStep>('account');
  // The "AI undecided" writes of a fresh install failed: the wizard's account
  // step blocks connecting an account until a retry succeeds.
  const [onboardingSetupError, setOnboardingSetupError] = useState<string | null>(null);
  const [viewMode, setViewMode] = useState<ViewMode>('inbox');
  const [inboxLayout, setInboxLayout] = usePersistedPref<InboxLayout>('inbox_layout', 'split', {
    parse: (raw) => (raw === 'split' || raw === 'full-width' ? raw : null),
    serialize: (v) => v,
  });
  // Resizable columns: folder sidebar and (split layout) email list widths.
  const [sidebarWidth, setSidebarWidth] = usePersistedPref<number>(
    SIDEBAR_COLUMN.prefKey,
    SIDEBAR_COLUMN.defaultWidth,
    { parse: (raw) => parseWidth(raw, SIDEBAR_COLUMN), serialize: String },
  );
  const [listWidth, setListWidth] = usePersistedPref<number>(LIST_COLUMN.prefKey, LIST_COLUMN.defaultWidth, {
    parse: (raw) => parseWidth(raw, LIST_COLUMN),
    serialize: String,
  });
  // Neither column may squeeze the reading area below its minimum width: the
  // handles measure how much room it has left when a drag or key press starts.
  const mainRef = useRef<HTMLElement>(null);
  const columnRoomToGrow = useCallback(() => readingAreaRoom(mainRef.current), []);
  // ...and when the space shrinks afterwards (the right dock opens, the window
  // narrows), the columns are drawn narrower: see `fitColumns` below.
  const columnSpace = useColumnSpace(mainRef);
  // Tag board "group by" dimension. Persisted in SQLite (never localStorage)
  // so the board opens on the dimension the user left it on.
  const [tagBoardType, setTagBoardType] = usePersistedPref<TagBoardType>('tagboard_tag_type', 'company', {
    parse: (raw) => (isTagBoardType(raw) ? raw : null),
    serialize: (v) => v,
  });
  // Block width. Persisted next to the dimension so the board reopens in the
  // layout the user left it in.
  const [tagBoardDensity, setTagBoardDensity] = usePersistedPref<TagBoardDensity>('tagboard_density', 'granular', {
    parse: (raw) => (isTagBoardDensity(raw) ? raw : null),
    serialize: (v) => v,
  });
  // Time slice. A custom range is not remembered: the board keeps it, and its
  // dates, only while it is open.
  const [tagBoardRange, setTagBoardRange] = usePersistedPref<TagBoardSavedRange>('tagboard_range', 'all', {
    parse: (raw) => (isTagBoardSavedRange(raw) ? raw : null),
    serialize: (v) => v,
  });
  // Sidebar row spacing (Settings → Appearance); plain-string pref like
  // tagboard_density. This is its only owner: the sidebar and the setting
  // both read it from here, so a change shows without a restart.
  const [sidebarDensity, setSidebarDensity] = usePersistedPref<SidebarDensity>(
    'sidebar_density',
    DEFAULT_SIDEBAR_DENSITY,
    {
      parse: (raw) => (isSidebarDensity(raw) ? raw : null),
      serialize: (v) => v,
    },
  );
  // The Memory and Tasks experimental flags ARE the master switches for the
  // backend extraction pipelines — they share the same `memory_enabled` /
  // `task_enabled` SQLite preference rows that `MemoryConfig.enabled` and
  // `TaskConfig.enabled` read on the Rust side. Toggling here both hides the
  // sidebar entry and stops extraction; previously these were two separate
  // keys, which let the pipeline keep running after the sidebar was hidden.
  const {
    enabled: tasksEnabled,
    setEnabled: setTasksEnabledRaw,
    refresh: refreshTasksEnabled,
  } = useTasksEnabledStore();
  const {
    enabled: memoriesEnabled,
    setEnabled: setMemoriesEnabledRaw,
    refresh: refreshMemoriesEnabled,
  } = useMemoryEnabledStore();
  const {
    enabled: lensesEnabled,
    setEnabled: setLensesEnabledRaw,
    refresh: refreshLensesEnabled,
  } = useLensesEnabledStore();
  const { enabled: skillsEnabled, refresh: refreshSkillsEnabled } = useSkillsEnabledStore();
  const { enabled: sharedDocsEnabled, refresh: refreshSharedDocsEnabled } = useSharedDocsEnabledStore();
  const { refresh: refreshTranslationEnabled } = useTranslationEnabledStore();
  const { refresh: refreshHelpDocsEnabled } = useHelpDocsEnabledStore();
  const setTasksEnabled = useCallback(
    (v: boolean) => {
      setTasksEnabledRaw(v).catch((err) => console.error('Failed to persist task_enabled', err));
    },
    [setTasksEnabledRaw],
  );
  const setMemoriesEnabled = useCallback(
    (v: boolean) => {
      setMemoriesEnabledRaw(v).catch((err) => console.error('Failed to persist memory_enabled', err));
    },
    [setMemoriesEnabledRaw],
  );
  const setLensesEnabled = useCallback(
    (v: boolean) => {
      setLensesEnabledRaw(v).catch((err) => console.error('Failed to persist lenses_enabled', err));
    },
    [setLensesEnabledRaw],
  );
  const [isInboxCollapsed, setIsInboxCollapsed] = useState(false);
  // Right dock: the chat panel or the calendar agenda, one at a time.
  // Persisted so the workspace layout survives a restart, the same way
  // `inbox_layout` does (`chat_panel_open` keeps its historical name).
  // Docked by default: chat is a primary surface, and a panel that starts
  // hidden makes it look absent. Persisted, so closing it sticks.
  const [isRightDockOpen, setIsRightDockOpen] = usePersistedPref<boolean>('chat_panel_open', true, {
    parse: (raw) => (raw === 'true' ? true : raw === 'false' ? false : null),
    serialize: (v) => String(v),
  });
  const [rightDockContent, setRightDockContent] = usePersistedPref<RightDockContent>('right_dock_content', 'chat', {
    parse: parseRightDockContent,
    serialize: (v) => v,
  });
  const openRightDock = useCallback(
    (content: RightDockContent) => {
      setRightDockContent(content);
      setIsRightDockOpen(true);
    },
    [setRightDockContent, setIsRightDockOpen],
  );
  const closeRightDock = useCallback(() => setIsRightDockOpen(false), [setIsRightDockOpen]);
  // Account the chat surfaces answer from. Chat is scoped to ONE account; in
  // unified ("All accounts") mode `effectiveAccountId` is merely the first
  // enabled one, so the user can retarget it independently of the list.
  // `null` = not yet retargeted, fall back to the mail view's account.
  const [chatAccountOverride, setChatAccountOverride] = useState<string | null>(null);
  const [isSearchOpen, setIsSearchOpen] = useState(false);
  const [isComposeOpen, setIsComposeOpen] = useState(false);
  const [composePrefillTo, setComposePrefillTo] = useState<string[] | undefined>(undefined);
  const [isAddAccountOpen, setIsAddAccountOpen] = useState(false);
  const [pendingOAuthProvider, setPendingOAuthProvider] = useState<'gmail' | 'outlook'>('gmail');
  const [addAccountError, setAddAccountError] = useState<string | null>(null);
  const [isAddAccountPickerOpen, setIsAddAccountPickerOpen] = useState(false);
  useOverlay(isAddAccountPickerOpen);
  const [isAddImapAccountOpen, setIsAddImapAccountOpen] = useState(false);
  const [accountSettingsAccountId, setAccountSettingsAccountId] = useState<string | null>(null);
  const [isRuleModalOpen, setIsRuleModalOpen] = useState(false);
  const [settingsTab, setSettingsTab] = useState<SettingsTab | null>(null);

  // Publish what the user is looking at so the chat can resolve "esto" / "aquí"
  // against it. A Settings tab is the more specific thing when it is open, so
  // it wins over the view behind it — the same precedence an open FORM has
  // over both (registered by the form component itself, see viewContextStore).
  const setBaseView = useViewContextStore((s) => s.setBaseView);
  const activeLensIdForChat = useLensStore((s) => s.activeLensId);
  useEffect(() => {
    setBaseView(baseViewToken(settingsTab, viewMode, activeLensIdForChat));
  }, [viewMode, settingsTab, activeLensIdForChat, setBaseView]);
  const [classificationRulePrefill, setClassificationRulePrefill] = useState<ClassificationRulePrefill | null>(null);
  const [rulePrefill, setRulePrefill] = useState<RuleFormPrefill | null>(null);
  const [selectedCategories, setSelectedCategories] = usePersistedPref<Set<EmailCategory>>(
    'inbox_categories',
    new Set(DEFAULT_CATEGORIES),
    {
      parse: (raw) => {
        const parsed = JSON.parse(raw);
        if (!Array.isArray(parsed)) return null;
        const valid = parsed.filter(
          (v): v is EmailCategory => typeof v === 'string' && VALID_CATEGORIES.has(v as EmailCategory),
        );
        return valid.length > 0 ? new Set(valid) : null;
      },
      serialize: (s) => JSON.stringify(Array.from(s)),
    },
  );
  const selectedCategoriesList = useMemo(() => Array.from(selectedCategories), [selectedCategories]);
  const [inboxActiveTab, setInboxActiveTab, inboxTabLoaded] = useInboxActiveTab();
  const virtualCategories = useVirtualCategoryStore((s) => s.categories);
  const virtualCategoriesLoaded = useVirtualCategoryStore((s) => s.loaded);
  const selectedTagChips = useVirtualCategoryStore((s) => s.selectedTagChips);
  const tagBarOpen = useVirtualCategoryStore((s) => s.tagBarOpen);
  const loadVirtualCategories = useVirtualCategoryStore((s) => s.load);
  const toggleTagChip = useVirtualCategoryStore((s) => s.toggleTagChip);
  const clearTagChips = useVirtualCategoryStore((s) => s.clearTagChips);
  const toggleTagBar = useVirtualCategoryStore((s) => s.toggleTagBar);
  const [virtualCategoriesModalOpen, setVirtualCategoriesModalOpen] = useState(false);
  const [virtualCategoryPrefillTags, setVirtualCategoryPrefillTags] = useState<TagCriterion[] | undefined>(undefined);

  useEffect(() => {
    void loadVirtualCategories();
  }, [loadVirtualCategories]);

  // If a user disables an experimental feature (or the master AI switch) while
  // currently viewing it, redirect to inbox. Chat / memory / tasks all require AI.
  useEffect(() => {
    if (viewMode === 'tasks' && (!tasksEnabled || !aiEnabled)) setViewMode('inbox');
    else if (viewMode === 'memory' && (!memoriesEnabled || !aiEnabled)) setViewMode('inbox');
    else if (viewMode === 'lenses' && (!lensesEnabled || !aiEnabled)) setViewMode('inbox');
    else if (viewMode === 'skills' && (!skillsEnabled || !aiEnabled)) setViewMode('inbox');
    else if (viewMode === 'documents' && !sharedDocsEnabled) setViewMode('inbox');
    else if (viewMode === 'chat' && !aiEnabled) setViewMode('inbox');
    else if (viewMode === 'tagboard' && !aiEnabled) setViewMode('inbox');
  }, [viewMode, tasksEnabled, memoriesEnabled, lensesEnabled, skillsEnabled, sharedDocsEnabled, aiEnabled]);

  // Another view asked to show a document in EO Docs (an attachment imported
  // from an email): switch to it.
  const docsOpenRequests = useSharedDocsStore((s) => s.openRequests);
  useEffect(() => {
    if (docsOpenRequests > 0 && sharedDocsEnabled) setViewMode('documents');
  }, [docsOpenRequests, sharedDocsEnabled]);
  const addLog = useLogStore((s) => s.addLog);
  const clearSearchQuery = useEmailStore((s) => s.clearSearchQuery);
  const tabs = useEmailStore((s) => s.tabs);
  const activeTabId = useEmailStore((s) => s.activeTabId);
  const openTab = useEmailStore((s) => s.openTab);
  const closeTab = useEmailStore((s) => s.closeTab);
  const setActiveTab = useEmailStore((s) => s.setActiveTab);
  const openComposeTab = useEmailStore((s) => s.openComposeTab);
  const setPendingChatDraft = useEmailStore((s) => s.setPendingChatDraft);

  // A message taken back from the outbox (Undo, or Edit in the Scheduled
  // view) reopens in a compose tab with everything it had — recipients,
  // subject, body with its inline images, attachments, and the message a
  // reply answers. Failures announced by the outbox link to the Scheduled view.
  useEffect(() => {
    const outbox = useOutboxStore.getState();
    outbox.setRestoreHandler((message) => {
      setViewMode('inbox');
      openComposeTab(message.accountId, message.to, message.subject, restoredBodyHtml(message), {
        ccAddresses: message.cc,
        bccAddresses: message.bcc,
        fileAttachments: message.attachments,
        replyToEmailId: message.replyToEmailId ?? undefined,
      });
    });
    outbox.setShowScheduledHandler(() => setViewMode('scheduled'));
    return () => {
      outbox.setRestoreHandler(null);
      outbox.setShowScheduledHandler(null);
    };
  }, [openComposeTab]);
  const activeTab = tabs.find((t) => t.id === activeTabId) ?? null;
  const previousSyncStatusRef = useRef<string | null>(null);

  const {
    accounts,
    activeAccount,
    activeAccountId,
    isUnified,
    queryAccountId,
    effectiveAccountId,
    setActiveAccount,
    addAccount,
    registerImapAccount,
    removeAccount,
    syncAccount,
    syncAllAccounts,
    reauthenticateAccount,
    moveAccountUp,
    moveAccountDown,
    setAccountEnabled,
    isSyncing,
    syncProgress,
    isLoading: accountsLoading,
    error: accountError,
    errorAccountId: accountErrorAccountId,
    failedAdd,
    clearError: clearAccountError,
    refetch: fetchAccounts,
  } = useAccounts();
  // The account a new blank message starts from (Settings → Appearance);
  // replies, drafts and links bring their own.
  const defaultSenderId = useDefaultSenderStore((s) => s.accountId);
  const newMessageAccount = newMessageAccountId(accounts, defaultSenderId, effectiveAccountId);

  // `accounts` can drop the id `removeAccount` filters it out synchronously,
  // before the `onDelete` handler below gets to clear this state — so this
  // can legitimately be null for one render right after a successful delete.
  const accountSettingsAccount = selectAccountById(accounts, accountSettingsAccountId);

  // Per-account calendar-integration opt-in (Settings → Calendar). The
  // backend gates sync/notifications/chat on the same pref; this store only
  // controls which surfaces are visible. Calendar UI (sidebar entry, view)
  // exists only while at least one account has the integration enabled.
  const calendarIntegrationIds = useCalendarIntegrationStore((s) => s.enabledIds);
  const calendarIntegrationLoaded = useCalendarIntegrationStore((s) => s.isLoaded);
  const loadCalendarIntegration = useCalendarIntegrationStore((s) => s.loadForAccounts);
  useEffect(() => {
    void loadCalendarIntegration(accounts);
  }, [accounts, loadCalendarIntegration]);
  const calendarFeeds = useCalendarIntegrationStore((s) => s.feedsByAccount);
  // The full calendar view needs an account with an enabled calendar; the
  // sidebar entry and the docked agenda only need an account at all, since
  // the panel is where an IMAP account learns how to subscribe to a feed.
  const calendarFeatureEnabled = useMemo(
    () => calendarEnabledAccounts(accounts, calendarIntegrationIds, calendarFeeds).length > 0,
    [accounts, calendarIntegrationIds, calendarFeeds],
  );
  const calendarPanelAvailable = useMemo(() => accounts.some((a) => a.enabled), [accounts]);
  // Leaving the calendar view when its last account gets switched off.
  useEffect(() => {
    if (viewMode === 'calendar' && calendarIntegrationLoaded && !calendarFeatureEnabled) setViewMode('inbox');
  }, [viewMode, calendarIntegrationLoaded, calendarFeatureEnabled]);

  // Inbox category tabs for the active account. Drives the filter chips in
  // <Inbox/> so users only see what they've opted into (Gmail) or what the
  // provider exposes (Outlook). Bumped by `accountSettingsVersion` to refetch
  // after the user saves new settings.
  //
  // `null` means "not yet known" — initial mount before the API resolves, or
  // no active account. Inbox renders no chips while this is null, avoiding a
  // flash of the hard-coded default trio.
  const [availableCategories, setAvailableCategories] = useState<EmailCategory[] | null>(null);
  const [availableCategoriesAccount, setAvailableCategoriesAccount] = useState<string | null>(null);
  const accountSettingsVersion = useAccountStore((s) => s.accountSettingsVersion);
  // Stable key over the enabled non-IMAP accounts so the categories effect
  // (and unified-mode consumers) don't re-run on every accounts array identity
  // change from fetchAccounts.
  const enabledCategoryAccountsKey = useMemo(
    () =>
      accounts
        .filter((a) => a.enabled && a.provider !== 'imap')
        .map((a) => a.id)
        .join(','),
    [accounts],
  );
  useEffect(() => {
    if (!activeAccountId) {
      setAvailableCategories(null);
      setAvailableCategoriesAccount(null);
      return;
    }
    // Unified mode: union of every enabled non-IMAP account's categories, so
    // the tab strip can filter the merged list. Single account: as before.
    const targets = isUnified ? enabledCategoryAccountsKey.split(',').filter(Boolean) : [activeAccountId];
    if (targets.length === 0) {
      setAvailableCategories(null);
      setAvailableCategoriesAccount(activeAccountId);
      return;
    }
    let cancelled = false;
    Promise.all(targets.map((id) => api.getAvailableCategories(id)))
      .then((results) => {
        if (cancelled) return;
        const valid = results.flat().filter((c): c is EmailCategory => VALID_CATEGORIES.has(c as EmailCategory));
        const union = Array.from(new Set(valid));
        // Empty list (IMAP, unknown provider) → null so showCategoryFilter
        // hides the chip strip entirely. Otherwise pass the provider-aware
        // set straight through.
        setAvailableCategories(union.length > 0 ? union : null);
        setAvailableCategoriesAccount(activeAccountId);
      })
      .catch(() => {
        if (cancelled) return;
        // Fallback to the conservative defaults rather than nothing — keeps
        // the inbox usable if the backend command transiently fails.
        setAvailableCategories([...DEFAULT_CATEGORIES]);
        setAvailableCategoriesAccount(activeAccountId);
      });
    return () => {
      cancelled = true;
    };
  }, [activeAccountId, accountSettingsVersion, isUnified, enabledCategoryAccountsKey]);
  const availableCategoriesLoaded = !activeAccountId || availableCategoriesAccount === activeAccountId;
  const inboxReady = viewMode !== 'inbox' || (inboxTabLoaded && virtualCategoriesLoaded && availableCategoriesLoaded);
  const enabledAccountIds = useMemo(() => accounts.filter((a) => a.enabled).map((a) => a.id), [accounts]);
  const scopedVirtualCategories = useMemo(
    () => virtualCategoriesForScope(virtualCategories, activeAccountId, isUnified, enabledAccountIds),
    [virtualCategories, activeAccountId, isUnified, enabledAccountIds],
  );
  const providerTabsShown = inboxShowsProviderTabs(accounts, activeAccount, isUnified);
  const showInboxCategoryFilter = providerTabsShown && viewMode === 'inbox';
  const visibleInboxProviderKeys = useMemo(
    () =>
      resolveVisibleProviderCategories(
        showInboxCategoryFilter ? (availableCategories ?? undefined) : undefined,
        viewMode === 'inbox' ? scopedVirtualCategories : [],
      ),
    [showInboxCategoryFilter, availableCategories, viewMode, scopedVirtualCategories],
  );
  const resolvedInboxTab = useMemo(
    () => resolveActiveInboxTab(inboxActiveTab, visibleInboxProviderKeys, scopedVirtualCategories, null),
    [inboxActiveTab, visibleInboxProviderKeys, scopedVirtualCategories],
  );
  const inboxQueryFilter = useMemo(
    () =>
      viewMode === 'inbox'
        ? buildInboxQueryFilter(resolvedInboxTab, scopedVirtualCategories, selectedTagChips, isUnified)
        : null,
    [viewMode, resolvedInboxTab, scopedVirtualCategories, selectedTagChips, isUnified],
  );

  // Secondary tag chips belong to the account being viewed; clear on account switch.
  // biome-ignore lint/correctness/useExhaustiveDependencies: activeAccountId is the reset trigger
  useEffect(() => {
    clearTagChips();
  }, [activeAccountId, clearTagChips]);

  const {
    emails,
    isLoading: emailsLoading,
    isLoadingMore,
    isLoadingThread,
    hasMore,
    selectedEmail,
    threadEmails,
    selectEmail,
    loadMore,
    retry: retryEmails,
    refetch: refetchEmails,
    silentRefetch: silentRefetchEmails,
    error: emailError,
    clearError: clearEmailError,
  } = useEmails(selectedCategoriesList, viewModeToMailbox(viewMode), inboxQueryFilter, inboxReady);

  // Keep stable refs so the sync effects always call the latest version.
  const refetchEmailsRef = useRef(refetchEmails);
  refetchEmailsRef.current = refetchEmails;
  const silentRefetchEmailsRef = useRef(silentRefetchEmails);
  silentRefetchEmailsRef.current = silentRefetchEmails;
  const viewModeRef = useRef(viewMode);
  viewModeRef.current = viewMode;
  const inboxQueryFilterRef = useRef(inboxQueryFilter);
  inboxQueryFilterRef.current = inboxQueryFilter;

  const [tabUnreadRefreshNonce, setTabUnreadRefreshNonce] = useState(0);
  const threadActionTick = useEmailStore((s) => s.threadActionTick);
  const inboxUnreadActivityKey = useMemo(() => emails.map((e) => `${e.id}:${e.isRead ? 1 : 0}`).join(','), [emails]);
  const inboxTabUnreadCounts = useInboxTabUnreadCounts({
    accountId: queryAccountId,
    hasAccount: Boolean(activeAccountId),
    isUnified,
    visibleProviderKeys: visibleInboxProviderKeys,
    scopedVirtualCategories,
    enabled: viewMode === 'inbox' && inboxReady,
    activityKey: inboxUnreadActivityKey,
    refreshNonce: tabUnreadRefreshNonce + threadActionTick,
  });
  // Sync batches arrive back to back — from every account at once in the
  // All-accounts view — and each refetch re-runs the list and count queries.
  const [syncBatchRefetch] = useState(() =>
    createThrottle(() => {
      silentRefetchEmailsRef.current();
      setTabUnreadRefreshNonce((n) => n + 1);
    }, SYNC_BATCH_REFETCH_INTERVAL_MS),
  );
  useEffect(() => () => syncBatchRefetch.cancel(), [syncBatchRefetch]);

  const {
    displayedFilters: smartFilters,
    activeFilter,
    isLoadingStats: isLoadingFilters,
    clearActiveFilter,
    pinFilter: handlePinFilter,
    unpinFilter: handleUnpinFilter,
    removeFilter: handleRemoveFilter,
    forceRefresh: forceRefreshFilters,
    addSenderAsFilter,
    hideSenderFromFilters: handleHideSenderFromFilters,
    isPinned: isFilterPinned,
  } = useSmartFilters();

  const {
    rules: attachmentRules,
    rulesAccountId: attachmentRulesAccountId,
    newRuleAccountId: attachmentNewRuleAccountId,
    setRuleAccountFromEmail: setAttachmentRuleAccountFromEmail,
    attachments,
    selectedAttachment,
    isLoading: isLoadingAttachments,
    isLoadingMore: isLoadingMoreAttachments,
    hasMore: hasMoreAttachments,
    totalCount: attachmentTotalCount,
    selectedTag,
    availableTags,
    checkedIds,
    listError: attachmentListError,
    isSelectingAll: isSelectingAllAttachments,
    retry: retryAttachments,
    createRule: createAttachmentRule,
    updateRule: updateAttachmentRule,
    deleteRule: deleteAttachmentRule,
    loadMore: loadMoreAttachments,
    selectAttachment,
    toggleChecked,
    toggleSelectAll,
    clearChecked,
    setSelectedTag,
    suggestions: attachmentRuleSuggestions,
    suggestionsLoading: attachmentSuggestionsLoading,
    dismissedSuggestions: dismissedAttachmentRuleSuggestions,
    restoreSuggestion: restoreAttachmentRuleSuggestion,
    refreshSuggestions: refreshAttachmentRuleSuggestions,
    dismissSuggestion: dismissAttachmentRuleSuggestion,
    acceptSuggestion: acceptAttachmentRuleSuggestion,
  } = useAttachments();

  // "All accounts" mixes accounts in the attachments list: each row and the
  // viewer name the account they belong to. The rules modal lists the rules of
  // every enabled account there, else those of one account.
  const accountEmailById = useMemo(() => new Map(accounts.map((a) => [a.id, a.email])), [accounts]);
  const attachmentRuleAccounts = useMemo(
    () =>
      accounts
        .filter((a) => (isUnified ? a.enabled : a.id === attachmentRulesAccountId))
        .map((a) => ({ id: a.id, email: a.email, colorClass: accountColorClass(accounts, a.id) })),
    [accounts, isUnified, attachmentRulesAccountId],
  );
  const getAttachmentAccountBadge = useMemo(() => {
    if (!isUnified) return undefined;
    return (attachment: Attachment) => ({
      colorClass: accountColorClass(accounts, attachment.accountId),
      label: accountEmailById.get(attachment.accountId) ?? attachment.accountId,
    });
  }, [isUnified, accounts, accountEmailById]);

  const handleChangeLayout = setInboxLayout;

  // Show the window once the React tree is mounted (it starts hidden to avoid the
  // transparent-blank flash while the WebView initialises).
  useEffect(() => {
    api.showMainWindow().catch(console.error);
  }, []);

  // Load the master AI enable/disable flag from the backend once on boot. Until
  // this resolves the store reports `enabled: true` (matching backend default
  // for upgrading users), so AI surfaces don't flicker off on cold start.
  useEffect(() => {
    refreshAi().catch((err) => console.error('Failed to load ai_enabled pref', err));
    refreshMemoriesEnabled().catch((err) => console.error('Failed to load memory_enabled pref', err));
    refreshTasksEnabled().catch((err) => console.error('Failed to load task_enabled pref', err));
    refreshLensesEnabled().catch((err) => console.error('Failed to load lenses_enabled pref', err));
    refreshTranslationEnabled().catch((err) => console.error('Failed to load ai_translation_enabled pref', err));
    refreshHelpDocsEnabled().catch((err) => console.error('Failed to load help_docs_enabled pref', err));
    refreshSkillsEnabled().catch((err) => console.error('Failed to load skills_enabled pref', err));
    refreshSharedDocsEnabled().catch((err) => console.error('Failed to load shared_docs_enabled pref', err));
  }, [
    refreshAi,
    refreshMemoriesEnabled,
    refreshTasksEnabled,
    refreshLensesEnabled,
    refreshTranslationEnabled,
    refreshSkillsEnabled,
    refreshSharedDocsEnabled,
  ]);

  // The "AI undecided" writes of a fresh install (`writeUndecided`).
  const prepareFreshInstall = useCallback(async () => {
    try {
      await writeUndecided(useAiStore.getState().setEnabled, api.setPref);
      setOnboardingSetupError(null);
    } catch (err) {
      const message = errorText(err);
      setOnboardingSetupError(message);
      addLog('error', 'system', `Could not prepare the first-run settings: ${message}`);
    }
  }, [addLog]);

  // Decide whether to show the onboarding wizard (`decideOnboarding`): the
  // inbox when it was completed; the wizard where it was left when it was
  // started; an upgrading user (accounts, no preference) is marked complete;
  // a fresh install gets the "AI undecided" writes and the wizard from the
  // account step.
  //
  // This must only run once per launch: if it re-fires after the wizard has
  // started and the user has just connected their first account, it would see
  // `accounts.length > 0` and decide again, unmounting the wizard mid-flow
  // (and taking AccountSettingsDialog with it). Gate on
  // `onboardingCompleted === null` so account adds during the wizard don't
  // re-trigger it.
  useEffect(() => {
    if (accountsLoading) return;
    if (onboardingCompleted !== null) return;
    let cancelled = false;
    void (async () => {
      try {
        const raw = await api.getPref('onboarding_completed');
        if (cancelled) return;
        switch (decideOnboarding(raw, accounts.length)) {
          case 'done':
            setOnboardingCompleted(true);
            return;
          case 'upgradeMarkDone':
            await api.setPref('onboarding_completed', 'true');
            if (!cancelled) setOnboardingCompleted(true);
            return;
          case 'resume':
            setWizardStep(firstStep(accounts.length));
            setOnboardingCompleted(false);
            return;
          case 'fresh':
            // Written before the wizard shows, so no account is connected
            // with AI still on.
            await prepareFreshInstall();
            if (cancelled) return;
            setWizardStep('account');
            setOnboardingCompleted(false);
            return;
        }
      } catch (err) {
        console.error('Failed to load onboarding pref', err);
        if (!cancelled) setOnboardingCompleted(true); // fail open — never trap the user behind the wizard
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [accountsLoading, accounts.length, onboardingCompleted, prepareFreshInstall]);

  const handleOnboardingComplete = useCallback(async () => {
    try {
      await api.setPref('onboarding_completed', 'true');
    } catch (err) {
      console.error('Failed to persist onboarding_completed', err);
    }
    setOnboardingCompleted(true);
  }, []);

  // Log on app startup
  useEffect(() => {
    addLog('info', 'system', 'EmailOps started');
  }, [addLog]);

  // Fix macOS WKWebView black screen after system sleep/wake.
  // The webview sometimes doesn't redraw itself; dispatching a resize event
  // forces a layout recalculation which triggers a repaint.
  useEffect(() => {
    const handleVisibilityChange = () => {
      if (document.visibilityState === 'visible') {
        window.dispatchEvent(new Event('resize'));
      }
    };
    document.addEventListener('visibilitychange', handleVisibilityChange);
    return () => document.removeEventListener('visibilitychange', handleVisibilityChange);
  }, []);

  // Log when accounts finish loading
  useEffect(() => {
    if (!accountsLoading && accounts.length > 0) {
      addLog('info', 'account', `Loaded ${accounts.length} account${accounts.length > 1 ? 's' : ''}`);
    }
    // Only run once when accounts first load
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [accountsLoading]);

  // Combine errors for display.
  //
  // Account-store errors are scoped: when `errorAccountId` is non-null the
  // error came from a sync-progress event (or a manual sync) for that
  // specific account. Suppress the banner unless the failing account is the
  // one currently selected — otherwise an auto-sync auth failure on
  // Account B would surface the "re-authenticate" banner while the user is
  // looking at Account A. Errors with `errorAccountId === null` are global
  // (fetch/add/remove account, etc.) and always display.
  // In unified ("All accounts") mode every enabled account is "active", so
  // scoped errors from any of them stay visible.
  const isScopedAccountError =
    accountErrorAccountId !== null && accountErrorAccountId !== activeAccountId && !isUnified;
  const visibleAccountError = isScopedAccountError ? null : accountError;
  const displayError = visibleAccountError || emailError;
  // Tell the user WHICH account the banner is about — essential in unified
  // mode / with several accounts, where "Sync error: …" alone is unactionable.
  const displayErrorAccountEmail =
    visibleAccountError && accountErrorAccountId
      ? (accounts.find((a) => a.id === accountErrorAccountId)?.email ?? null)
      : null;
  const clearError = useCallback(() => {
    clearAccountError();
    clearEmailError();
  }, [clearAccountError, clearEmailError]);

  // What the banner's "Sign in again" does: retry a failed add, or re-auth the
  // account the error belongs to (falling back to the active account).
  const signInAgainPlan = useMemo(
    () =>
      planSignInAgain({ error: accountError, errorAccountId: accountErrorAccountId, failedAdd, effectiveAccountId }),
    [accountError, accountErrorAccountId, failedAdd, effectiveAccountId],
  );

  const handleReauthenticate = useCallback(async () => {
    // A failed add left no account behind: reopen the add dialog for the same
    // provider so the user can pick the sync window and retry the sign-in.
    if (signInAgainPlan.kind === 'add') {
      clearError();
      setAddAccountError(null);
      setPendingOAuthProvider(signInAgainPlan.provider);
      setIsAddAccountOpen(true);
      return;
    }
    if (signInAgainPlan.kind === 'none') return;

    const targetAccountId = signInAgainPlan.accountId;

    // IMAP accounts don't have OAuth — credentials live in the keychain and
    // typically need a fresh password (e.g. provider rotated the app
    // password). Open the account settings dialog where the user can update
    // and re-test their credentials. The dialog's Save handler already runs
    // a sync afterwards, mirroring the OAuth path below.
    const targetAccount = accounts.find((a) => a.id === targetAccountId);
    if (targetAccount?.provider === 'imap') {
      addLog('info', 'account', 'Update IMAP credentials to re-authenticate.');
      clearError();
      setAccountSettingsAccountId(targetAccountId);
      return;
    }

    try {
      addLog('info', 'account', 'Re-authenticating account...');
      await reauthenticateAccount(targetAccountId);
      addLog('success', 'account', 'Re-authentication successful');
      clearError();
      await syncAccount(targetAccountId);
    } catch (error) {
      addLog('error', 'account', `Re-authentication failed: ${error}`);
      console.error('Re-authentication failed:', error);
    }
  }, [signInAgainPlan, accounts, reauthenticateAccount, clearError, syncAccount, addLog]);

  const openMailto = useCallback(
    (accountId: string, mailto: ParsedMailto) => {
      setViewMode('inbox');
      openComposeTab(accountId, mailto.to, mailto.subject, mailto.body ? plainTextToHtml(mailto.body) : '', {
        ccAddresses: mailto.cc,
        bccAddresses: mailto.bcc,
        insertSignature: true,
      });
    },
    [openComposeTab],
  );
  useMailtoRequests(newMessageAccount, openMailto);

  // Open a compose tab pre-filled with a feedback email in the current UI
  // language. Runtime facts (app version, OS, AI provider) are gathered here
  // and interpolated into the localized body's "technical info" line.
  const handleGiveFeedback = useCallback(
    async (type: FeedbackType) => {
      if (!newMessageAccount) return;
      try {
        const [diag, ai] = await Promise.all([api.getAppDiagnostics(), api.getAiConfig()]);
        // Use the i18next singleton so the fully-qualified `compose:` keys type-
        // check without widening this component's `t` namespace binding.
        const { to, subject, body } = buildFeedbackEmail(type, (key, options) => i18n.t(key, options ?? {}), {
          appVersion: diag.appVersion,
          osPlatform: diag.osPlatform,
          osVersion: diag.osVersion,
          arch: diag.arch,
          translated: diag.translated,
          aiProvider: ai.provider,
          aiModel: ai.model,
        });
        setViewMode('inbox');
        // Preserve the template's blank lines (answer space between questions)
        // as empty paragraphs rather than collapsing them.
        openComposeTab(newMessageAccount, [to], subject, plainTextToParagraphsHtml(body));
      } catch (error) {
        addLog('error', 'system', `Failed to open feedback email: ${errorText(error)}`);
      }
    },
    [newMessageAccount, openComposeTab, addLog],
  );

  // Keep the memory store (tasks + badge counts) in sync with the active
  // account (first enabled account in unified mode — memory/tasks stay
  // per-account). Runs once per account switch — individual refreshes after
  // user actions are driven by the store itself.
  useEffect(() => {
    if (effectiveAccountId) {
      void useMemoryStore.getState().loadForAccount(effectiveAccountId);
    } else {
      useMemoryStore.getState().reset();
    }
  }, [effectiveAccountId]);

  // Sidebar view switch, also used by the `g` go-to shortcuts.
  const handleSetViewMode = useCallback(
    (mode: ViewMode) => {
      const plan = planViewChange(mode, inboxLayout);
      if (plan.resetInboxFilters) {
        clearSearchQuery();
        clearActiveFilter();
        setSelectedCategories(new Set<EmailCategory>(['primary']));
      }
      if (plan.closeOpenEmail) {
        setActiveTab(null);
        void selectEmail(null);
      }
      setViewMode(mode);
    },
    [inboxLayout, clearSearchQuery, clearActiveFilter, setSelectedCategories, setActiveTab, selectEmail],
  );

  // Keyboard shortcuts (src/lib/shortcuts.ts; `?` lists them). One handler
  // for the whole app, honouring the Settings → Appearance switch.
  useEffect(() => {
    void useShortcutStore.getState().loadEnabled();
    void useAutoAdvanceStore.getState().loadMode();
    void useConversationViewStore.getState().load();
    void useUndoWindowStore.getState().load();
    void useDefaultSenderStore.getState().load();
  }, []);
  const listView = isEmailListView(viewMode);
  const conversationShown =
    showsReadingPane(viewMode) && (activeTab ? activeTab.type === 'thread' : selectedEmail !== null);
  useGlobalShortcuts({
    listView,
    layout: inboxLayout,
    openConversation: conversationShown,
    openEmailId: activeTab ? null : (selectedEmail?.id ?? null),
    openEmail: (email) => {
      setActiveTab(null);
      void selectEmail(email, undefined, { markRead: true });
    },
    closeConversation: () => {
      if (activeTab) closeTab(activeTab.id);
      void selectEmail(null);
    },
    compose: () => {
      if (newMessageAccount) setIsComposeOpen(true);
    },
    focusSearch: () => {
      // Full-width list: the inline search box; elsewhere the search overlay.
      const inline =
        listView && inboxLayout === 'full-width' && !conversationShown
          ? document.querySelector<HTMLInputElement>('input[data-shortcut-search]')
          : null;
      if (inline) inline.focus();
      else setIsSearchOpen(true);
    },
    openSearchPalette: () => setIsSearchOpen(true),
    goTo: handleSetViewMode,
  });

  // Route translation events (language-detected / email-translated /
  // translation-failed) into the translation store. Idempotent.
  useEffect(() => {
    initTranslationListeners();
  }, []);

  // Listen for backend events and convert to log entries
  useEffect(() => {
    const unlisteners: Promise<() => void>[] = [];

    unlisteners.push(
      listen<{ status: string; current: number; total: number; message: string }>('embedding-progress', (event) => {
        const { status, message } = event.payload;
        if (status === 'starting' || status === 'clearing') {
          addLog('info', 'embeddings', message);
        } else if (status === 'complete') {
          addLog('success', 'embeddings', message);
        } else if (status === 'error') {
          addLog('error', 'embeddings', message);
        } else if (status === 'generating' && event.payload.current % 10 === 0) {
          addLog('debug', 'embeddings', message);
        }
      }),
    );

    unlisteners.push(
      listen<{ level: string; source: string; message: string }>('app-log', (event) => {
        const { level, source, message } = event.payload;
        addLog(isLogLevel(level) ? level : 'info', isLogSource(source) ? source : 'system', message);
      }),
    );

    // Upcoming-meeting reminder — the backend fires this alongside the OS
    // notification (whose click macOS can't deliver), so the in-app banner is
    // the actionable surface. Validate the payload shape before trusting it.
    unlisteners.push(
      listen<{ event: CalendarEvent }>('meeting-reminder', (event) => {
        const meeting = event.payload?.event;
        if (meeting && typeof meeting.id === 'string' && typeof meeting.startTime === 'number') {
          useReminderStore.getState().show(meeting);
        } else {
          console.error('Ignoring malformed meeting-reminder payload', event.payload);
        }
      }),
    );

    // New-release notification — the backend checks GitHub daily and emits
    // this when it first sees a newer release; the update store is seeded at
    // startup from the prefs that check persists. The store owns the sticky
    // toast (`remind`): shown until the user updates, snoozed for 24 hours
    // whenever they close it. It also feeds the persistent sidebar link.
    void useUpdateStore
      .getState()
      .load()
      .then(() => useUpdateStore.getState().remind(UPDATE_TOAST_HOST, nowSecs()));

    // A CUDA build that cannot find the CUDA Toolkit runs AI on the CPU. That
    // is decided in `main` before the webview exists, so ask instead of listen.
    void showGpuRuntimeNotice({
      getNotice: api.getGpuRuntimeNotice,
      addToast: (toast) => useToastStore.getState().addToast(toast),
      addLog: (level, source, message) => useLogStore.getState().addLog(level, source, message),
      t: (key) => i18n.t(key),
      openUrl: (url) => {
        void openExternal(url).catch((err) => {
          useLogStore.getState().addLog('error', 'system', `Failed to open the CUDA download page: ${errorText(err)}`);
        });
      },
    });
    unlisteners.push(
      listen<UpdateAvailablePayload>('app-update-available', (event) => {
        const update = sanitizeAvailableUpdate(event.payload);
        if (!update) {
          console.error('Ignoring malformed or unsafe app-update-available payload', event.payload);
          return;
        }
        useUpdateStore.getState().setAvailable(update);
        useUpdateStore.getState().remind(UPDATE_TOAST_HOST, nowSecs());
      }),
    );

    // Snoozed conversations came back (the backend wake-up ticker): refresh
    // the list in place so they appear at the top, unread, with their marker.
    unlisteners.push(
      listen<{ threads: unknown }>('snoozes-woken', (event) => {
        if (Array.isArray(event.payload?.threads)) {
          silentRefetchEmailsRef.current();
        } else {
          console.error('Ignoring malformed snoozes-woken payload', event.payload);
        }
      }),
    );

    // A "Delete forever" / "Empty" run ended: what it removed leaves the list.
    // Its dialog shows the outcome.
    unlisteners.push(
      listen('delete-forever-finished', () => {
        silentRefetchEmailsRef.current();
      }),
    );

    // The outbox dispatcher sent or failed queued messages (undo send /
    // scheduled send): update the Scheduled view, announce failures, show the
    // Sent copy and refresh an open conversation a queued reply landed in.
    unlisteners.push(
      listen<OutboxUpdated>('outbox-updated', (event) => {
        const update = event.payload;
        if (!Array.isArray(update?.sent) || !Array.isArray(update?.failed)) {
          console.error('Ignoring malformed outbox-updated payload', update);
          return;
        }
        useOutboxStore.getState().applyUpdate(update);
        if (update.sent.length === 0) return;
        const emails = useEmailStore.getState();
        emails.bumpSentRefresh();
        for (const sent of update.sent) {
          if (!sent.threadId) continue;
          const open =
            emails.selectedEmail?.threadId === sent.threadId ||
            emails.tabs.some((t) => t.type === 'thread' && t.threadId === sent.threadId);
          if (open) void emails.refreshThread(sent.accountId, sent.threadId);
        }
      }),
    );

    // Backend-initiated calendar-integration change (permission-denied
    // auto-disable): the pref is already persisted — just mirror it so the
    // calendar surfaces hide immediately.
    unlisteners.push(
      listen<{ accountId: string; enabled: boolean }>('calendar-integration-changed', (event) => {
        const payload = event.payload;
        if (payload && typeof payload.accountId === 'string' && typeof payload.enabled === 'boolean') {
          useCalendarIntegrationStore.getState().applyBackendChange(payload.accountId, payload.enabled);
        } else {
          console.error('Ignoring malformed calendar-integration-changed payload', payload);
        }
      }),
    );

    unlisteners.push(
      listen<{
        provider: string;
        model: string;
        operation: string;
        promptTokens: number;
        completionTokens: number;
        costUsd: number;
        status: string;
        timestamp: number;
      }>('ai_log', (event) => {
        const { provider, model, operation, promptTokens, completionTokens, costUsd, status } = event.payload;
        const costStr = costUsd > 0 ? ` ($${costUsd.toFixed(4)})` : '';
        const tokens = promptTokens + completionTokens;
        addLog(
          status === 'ok' ? 'success' : 'error',
          'ai',
          `${provider}/${model} → ${operation}: ${tokens} tokens${costStr}`,
        );
      }),
    );

    // The junk display preference drives whether flagged rows are faded or
    // removed from the list, so it has to be in the store before the first render
    // of the inbox rather than fetched per row.
    void useJunkStore.getState().loadConfig();

    // Junk verdicts land asynchronously after each sync pass. Merge the chip
    // into whatever tags the row already cached rather than replacing them —
    // classification and junk scoring run independently and neither should
    // clobber the other's result.
    unlisteners.push(
      listen<{ emailId: string; kind: string }>('email-junk-scored', (event) => {
        const { emailId, kind } = event.payload;
        const now = Math.floor(Date.now() / 1000);
        // Clear the junk store's cached miss so an open message picks up a
        // verdict that landed after it was first rendered.
        useJunkStore.getState().invalidate(emailId);
        void useJunkStore.getState().loadVerdicts([emailId]);
        const existing = useTagStore.getState().tagsByEmail[emailId] ?? [];
        useTagStore
          .getState()
          .setEmailTags(emailId, [
            ...existing.filter((t) => t.tagType !== 'junk'),
            { emailId, tagType: 'junk', tagValue: kind, confidence: null, createdAt: now },
          ]);
      }),
    );

    // Listen for email classification events (real-time tag updates)
    unlisteners.push(
      listen<{ emailId: string; tags: ClassifiedTags }>('email-classified', (event) => {
        const { emailId, tags } = event.payload;
        const now = Math.floor(Date.now() / 1000);
        const existing = useTagStore.getState().tagsByEmail[emailId] ?? [];
        useTagStore.getState().setEmailTags(emailId, mergeClassifiedTags(existing, emailId, tags, now));
      }),
    );

    // Refresh tag-filtered inbox views (virtual categories, Primary with
    // hideFromPrimary, secondary tag chips), tab unread badges and the
    // left-sidebar Smart Filters (plus an active sidebar tag filter) when
    // classification, reclassify-all or rule reclassification commits a
    // batch (every 20 emails) or finishes.
    const CLASSIFIED_FILTER_TYPES = new Set(['company', 'priority', 'intent', 'topic']);
    unlisteners.push(
      listen<{ accountId: string; status: string; current: number; total: number }>(
        'classification-progress',
        (event) => {
          const { accountId, status, current, total } = event.payload;
          const isComplete = status === 'complete';
          const isBatchFlush = status === 'classifying' && current > 0 && current % 20 === 0;
          if (!isComplete && !isBatchFlush) return;

          useFilterStore
            .getState()
            .refreshTags(accountId)
            .catch((error) => {
              addLog('error', 'system', `Failed to refresh smart filters after classification: ${errorText(error)}`);
            });

          if (!isComplete) return;
          if (total > 0) setTabUnreadRefreshNonce((n) => n + 1);
          const filterState = useFilterStore.getState();
          const currentScope = filterState.currentAccountId;
          const inScope = currentScope === ALL_ACCOUNTS_ID || currentScope === accountId;
          const sidebarFilterAffected =
            inScope && !!filterState.activeFilter && CLASSIFIED_FILTER_TYPES.has(filterState.activeFilter.type);
          if (
            sidebarFilterAffected ||
            shouldRefetchOnClassificationComplete(viewModeRef.current, inboxQueryFilterRef.current, event.payload)
          ) {
            silentRefetchEmailsRef.current();
          }
        },
      ),
    );

    // Chat streaming — tokens and source citations from the backend chat service.
    // Coalesce rapid token deltas to at most one store update per animation
    // frame; done/error/replace events flush synchronously in exact order.
    const streamBatcher = createStreamBatcher((payload) => {
      useChatStore.getState().handleStreamToken(payload);
    });
    unlisteners.push(
      listen<ChatStreamEvent>('chat-stream', (event) => {
        streamBatcher.push(event.payload);
      }),
    );
    unlisteners.push(
      listen<ChatPhaseEvent>('chat-phase', (event) => {
        useChatStore.getState().handlePhase(event.payload);
      }),
    );
    unlisteners.push(
      listen<ChatResearchProgressEvent>('chat-research-progress', (event) => {
        useChatStore.getState().handleResearchProgress(event.payload);
      }),
    );
    unlisteners.push(
      listen<unknown>('chat-tool-approval', (event) => {
        useChatStore.getState().handleToolApproval(event.payload);
      }),
    );
    unlisteners.push(
      listen<ChatToolApprovalClosedEvent>('chat-tool-approval-closed', (event) => {
        useChatStore.getState().handleToolApprovalClosed(event.payload);
      }),
    );
    // The backend held a close / Cmd+Q because research is reading.
    unlisteners.push(
      listen('research-exit-requested', () => {
        useChatStore.getState().handleResearchExitRequested();
      }),
    );
    unlisteners.push(
      listen<ChatSourcesEvent>('chat-sources', (event) => {
        useChatStore.getState().handleSources(event.payload);
      }),
    );
    unlisteners.push(
      listen<ChatTraceEvent>('chat-trace', (event) => {
        useChatStore.getState().handleTrace(event.payload);
      }),
    );
    unlisteners.push(
      listen<ChatRenamedEvent>('chat-renamed', (event) => {
        useChatStore.getState().handleRenamed(event.payload);
      }),
    );

    // Chat tools can emit side-effects after a successful tool call (e.g.
    // `generate_email_draft` asks us to open the composer with the saved
    // draft). One channel, tagged-enum payload — the pure dispatcher in
    // `chatToolEffects.ts` switches on `kind`. Adding a new effect = add a
    // case in that helper + a variant on `ToolEffect` in
    // `src-tauri/src/services/chat/tools/mod.rs`. No per-effect plumbing.
    unlisteners.push(
      listen<ChatToolEffectPayload>('chat-tool-effect', (event) => {
        handleChatToolEffect(event.payload, {
          openComposeTab,
          // Reply path — seed the pending draft so EmailView can prepend
          // the body onto the freshly-built quoted template, then drive
          // navigation to the matching thread the same way the email-list
          // click handler does. `getState()` reads the latest action ref
          // rather than capturing a closure over the not-yet-declared
          // useEmailStore hook above the listener mount.
          openThreadReply: (accountId, emailId, body, draftId) => {
            setPendingChatDraft({ emailId, body, draftId });
            useEmailStore.getState().navigateToEmail(accountId, emailId);
          },
          // Switch away from the chat view so the compose tab the chat just
          // appended actually becomes visible. Without this the tab is
          // created but the user keeps seeing the chat panel and the draft
          // looks like a silent no-op.
          navigateToInbox: () => setViewMode('inbox'),
          // "How do I…" answers that cite a guide section open the matching
          // Settings tab or view (`ToolEffect::NavigateTo`). Both targets are
          // re-validated in the dispatcher against the typed allowlists.
          openSettingsTab: (tab) => setSettingsTab(tab),
          navigateToView: (view) => setViewMode(view),
          // A form the chat filled: park the values where the owning component
          // picks them up, then switch to the view that hosts it. The dialog
          // opens non-blocking, so the chat panel stays visible and usable
          // while the user reviews what the model wrote.
          openFilledForm: (formId, values, missingRequired) => {
            useFormFillStore.getState().setFilledForm(formId, values, missingRequired);
            if (formId === 'lens.create') setViewMode('lenses');
          },
          log: addLog,
        });
      }),
    );

    return () => {
      streamBatcher.cancel();
      unlisteners.forEach((p) => {
        void p.then((fn) => fn());
      });
    };
  }, [addLog]);

  // Bring a snoozed update toast back once its 24 hours are up, also in
  // sessions that stay open for days.
  useEffect(() => {
    const timer = setInterval(
      () => useUpdateStore.getState().remind(UPDATE_TOAST_HOST, nowSecs()),
      UPDATE_REMINDER_CHECK_MS,
    );
    return () => clearInterval(timer);
  }, []);

  // Sync emails when active account changes
  useEffect(() => {
    if (!activeAccountId || accountsLoading) return;

    // Unified ("All accounts") mode: reset the list and enqueue a sync for
    // every enabled account. The backend runs per-account queues, so the
    // syncs proceed independently; progress events drive list refreshes.
    if (isUnified) {
      // Keyed on the account: this effect also re-runs when the account list
      // reloads, and a same-account reset closed every tab and emptied the
      // chat mid-conversation.
      useEmailStore.getState().resetForAccount(activeAccountId);
      useChatStore.getState().resetForAccount(activeAccountId);

      if (!useConnectivityStore.getState().isOnline) {
        addLog('info', 'sync', 'Sync skipped — currently offline.');
        return;
      }
      const pendingSetupId = useAccountStore.getState().setupPendingAccountId;
      const toSync = accounts.filter((a) => a.enabled && a.id !== pendingSetupId).map((a) => a.id);
      if (toSync.length === 0) return;

      addLog('info', 'sync', `Syncing ${toSync.length} account${toSync.length > 1 ? 's' : ''}...`);
      syncAllAccounts(toSync).catch((err) => {
        if (useConnectivityStore.getState().isOnline) {
          addLog('error', 'sync', `Sync failed: ${err}`);
          console.error('Sync failed:', err);
        }
      });
      return;
    }

    const account = accounts.find((a) => a.id === activeAccountId);
    if (!account) return;

    // Track if this effect was cleaned up (account changed)
    const abortController = { cancelled: false };

    // Reset emails and chat state when switching accounts to avoid showing
    // stale data — only on a real switch (see `resetForAccount`).
    useEmailStore.getState().resetForAccount(activeAccountId);
    useChatStore.getState().resetForAccount(activeAccountId);

    // Skip sync for disabled accounts — still load cached emails
    if (!account.enabled) {
      refetchEmailsRef.current();
      return;
    }

    // Skip the auto-sync while the onboarding setup dialog is still open for
    // this account: the user hasn't picked a sync window yet, so syncing now
    // would run with sync_from_timestamp = null. The dialog's save handler
    // calls syncAccount() explicitly after persisting the chosen window.
    if (useAccountStore.getState().setupPendingAccountId === activeAccountId) {
      refetchEmailsRef.current();
      return;
    }

    // Skip the auto-sync when the OfflineBanner is already telling the user
    // why nothing's updating — a real sync attempt would only fail with an
    // HTTP error and spam the output panel for no actionable reason. The
    // backend's poll loops are similarly gated; both resume on reconnect.
    if (!useConnectivityStore.getState().isOnline) {
      refetchEmailsRef.current();
      addLog('info', 'sync', 'Sync skipped — currently offline.');
      return;
    }

    addLog('info', 'sync', `Syncing ${account.email}...`);

    syncAccount(activeAccountId).catch((err) => {
      // Only log if this sync wasn't cancelled. Suppress when offline: the
      // banner already communicates the reason, and `err` here is just the
      // generic transport failure.
      if (!abortController.cancelled && useConnectivityStore.getState().isOnline) {
        addLog('error', 'sync', `Sync failed: ${err}`);
        console.error('Sync failed:', err);
      }
    });

    // Cleanup: mark this sync as cancelled if account changes
    return () => {
      abortController.cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeAccountId, accountsLoading]);

  useEffect(() => {
    const status = syncProgress?.status ?? null;
    const previousStatus = previousSyncStatusRef.current;
    previousSyncStatusRef.current = status;

    // In unified mode progress from ANY account affects the merged list, so
    // accept every account's events; otherwise only the active account's.
    if (!syncProgress || (!isUnified && syncProgress.accountId !== activeAccountId)) {
      return;
    }

    // Refresh the open thread (selected pane / thread tab) for the synced
    // account, so a just-sent optimistic row is transparently swapped for the
    // provider's reconciled copy. Read the store fresh — capturing thread
    // state in this closure would go stale (see src/CLAUDE.md).
    const refreshOpenThread = () => {
      const emailStore = useEmailStore.getState();
      const selected = emailStore.selectedEmail;
      if (selected && selected.accountId === syncProgress.accountId) {
        void emailStore.refreshThread(selected.accountId, selected.threadId);
      }
      const activeTab = emailStore.tabs.find((t) => t.id === emailStore.activeTabId);
      if (
        activeTab?.type === 'thread' &&
        activeTab.accountId === syncProgress.accountId &&
        activeTab.threadId !== selected?.threadId
      ) {
        void emailStore.refreshThread(activeTab.accountId, activeTab.threadId);
      }
    };

    if (status === 'batch') {
      // New emails were just written to DB — refresh the list in-place so they
      // appear while the rest of the sync is still running.
      syncBatchRefetch.call();
      refreshOpenThread();
    }

    if (status === 'complete' && previousStatus !== 'complete') {
      // Use silent refresh so the list updates in-place without a loading spinner
      // or scroll-position reset — the sync should be transparent to the user.
      syncBatchRefetch.flush();
      // Always recount tab unread badges on sync completion: new mail in another
      // category or read-state changes from another device may not alter the
      // visible tab's row list (and AI classification may be off).
      setTabUnreadRefreshNonce((n) => n + 1);
      refreshOpenThread();
      // An idle sync leaves the stats as they were; skip the recompute.
      if (syncStoredMail(syncProgress)) {
        useFilterStore
          .getState()
          .refreshAfterSync(syncProgress.accountId)
          .catch((error) => {
            addLog('error', 'system', `Failed to refresh smart filters after sync: ${errorText(error)}`);
          });
      }
    }
  }, [activeAccountId, isUnified, syncProgress, syncBatchRefetch, addLog]);

  // After every successful send the backend has already stored the optimistic
  // Sent row — refetch the list so the message appears instantly (most visibly
  // in the Sent view). `sentRefreshTick` is bumped by the reply/compose flows.
  const sentRefreshTick = useEmailStore((s) => s.sentRefreshTick);
  useEffect(() => {
    if (sentRefreshTick === 0) return;
    silentRefetchEmailsRef.current();
  }, [sentRefreshTick]);

  // Refresh the merged list when the enabled-account set changes while in
  // unified mode (toggling an account on/off must add/remove its emails).
  const enabledAccountsKey = useMemo(
    () =>
      accounts
        .filter((a) => a.enabled)
        .map((a) => a.id)
        .join(','),
    [accounts],
  );
  // A different set of accounts is a different list: merging a refresh into it
  // would keep the rows of a disabled account below the first page.
  const lastEnabledAccountsKey = useRef(enabledAccountsKey);
  useEffect(() => {
    if (lastEnabledAccountsKey.current === enabledAccountsKey) return;
    lastEnabledAccountsKey.current = enabledAccountsKey;
    if (isUnified) {
      refetchEmailsRef.current();
      useFilterStore
        .getState()
        .refreshTags()
        .catch((error) => {
          addLog('error', 'system', `Failed to refresh smart filters after account toggle: ${errorText(error)}`);
        });
    }
  }, [isUnified, enabledAccountsKey, addLog]);

  const handleSearchSelect = useCallback(
    (email: Parameters<typeof selectEmail>[0]) => {
      if (!email) return;
      setViewMode((prev) => (isEmailListView(prev) ? prev : 'inbox'));
      setActiveTab(null);
      selectEmail(email);
    },
    [selectEmail, setActiveTab],
  );

  const handleApplySearch = useCallback(
    (query: string) => {
      setViewMode((prev) => (isEmailListView(prev) ? prev : 'inbox'));
      // The highlighted smart filter follows the query (filterStore).
      useEmailStore.getState().setSearchQuery(query);
    },
    [addLog],
  );

  // A smart filter writes its query into the search box (DECISIONS
  // 2026-10-08): a click replaces the search — or clears it when that filter
  // is the whole search already — and a right-click adds it to the search.
  // Either runs inside the current mail view; from any other view it opens
  // the inbox.
  const applySmartFilterQuery = useCallback(
    (query: string | null) => {
      setViewMode((prev) => (isEmailListView(prev) ? prev : 'inbox'));
      // A filter can match mail in any category; the tabs are disabled while
      // the query is set, and All is what they show then.
      setSelectedCategories(new Set(VALID_CATEGORIES));
      // Close any open email / tab so the filtered list becomes visible.
      // Without this the EmailView keeps rendering on top of the list when
      // the user clicks a sidebar filter (Bug: filter changes but open email stays).
      setActiveTab(null);
      void selectEmail(null);
      if (query) {
        useEmailStore.getState().setSearchQuery(query);
      } else {
        clearSearchQuery();
      }
    },
    [addLog, clearSearchQuery, selectEmail, setActiveTab, setSelectedCategories],
  );

  const handleToggleSmartFilter = useCallback(
    (filter: ActiveFilter) => {
      const isActive = activeFilter?.type === filter.type && activeFilter?.value === filter.value;
      applySmartFilterQuery(isActive ? null : filterToken(filter));
    },
    [activeFilter, applySmartFilterQuery],
  );

  const handleAppendSmartFilter = useCallback(
    (filter: ActiveFilter) => {
      applySmartFilterQuery(appendFilterToken(useEmailStore.getState().searchQuery, filter));
    },
    [applySmartFilterQuery],
  );

  // Shared by the sidebar and the cmd+k palette.
  const handleSelectAccount = useCallback(
    (id: string) => {
      // The tag board is scope-aware, so a scope change keeps you on it;
      // every other view is single-account and returns to the inbox.
      setViewMode((prev) => planAccountSwitchView(prev));
      // The search (and the filter it names) carries over: the list says
      // when it is active and empty, with a button to clear it.
      setSelectedCategories(new Set<EmailCategory>(['primary']));
      setActiveAccount(id);
    },
    [setSelectedCategories, setActiveAccount],
  );

  // cmd+k: the places it offers mirror the sidebar and Settings, and opening
  // one goes through the same handler the sidebar uses.
  const paletteFolders = useFolderStore((s) => s.folders);
  const paletteLenses = useLensStore((s) => s.lenses);
  // The category tabs the inbox shows, whichever view is open now (the inbox's
  // own list is only computed while it is the view).
  const paletteInboxCategories = useMemo(
    () =>
      resolveVisibleProviderCategories(
        providerTabsShown ? (availableCategories ?? undefined) : undefined,
        scopedVirtualCategories,
      ),
    [providerTabsShown, availableCategories, scopedVirtualCategories],
  );
  const paletteItems = useMemo(
    () =>
      isSearchOpen
        ? buildPaletteItems({
            t: (key) => t(key as 'sidebar:inbox'),
            en: (key) => i18n.t(key as 'sidebar:inbox', { lng: 'en' }),
            accounts,
            activeAccount,
            isUnified,
            aiEnabled,
            tasksEnabled,
            memoriesEnabled,
            lensesEnabled,
            skillsEnabled,
            sharedDocsEnabled,
            calendarEntry: calendarPanelAvailable,
            folders: paletteFolders,
            smartFilters,
            lenses: paletteLenses,
            inboxCategories: paletteInboxCategories,
            virtualCategories: scopedVirtualCategories,
          })
        : [],
    [
      isSearchOpen,
      t,
      accounts,
      activeAccount,
      isUnified,
      aiEnabled,
      tasksEnabled,
      memoriesEnabled,
      lensesEnabled,
      skillsEnabled,
      sharedDocsEnabled,
      calendarPanelAvailable,
      paletteFolders,
      smartFilters,
      paletteLenses,
      paletteInboxCategories,
      scopedVirtualCategories,
    ],
  );

  const handleSelectInboxTab = useCallback(
    (tab: InboxTabKey) => {
      setInboxActiveTab(tab);
      if (tab.kind === 'category') {
        setSelectedCategories(new Set([tab.category]));
      } else {
        setSelectedCategories(new Set(VALID_CATEGORIES));
      }
    },
    [setInboxActiveTab, setSelectedCategories],
  );

  const runPaletteTarget = useCallback(
    (target: PaletteTarget) => {
      switch (target.type) {
        case 'view':
          // The sidebar's Chat entry keeps the open email (onOpenChatView).
          if (target.view === 'chat') setViewMode('chat');
          else handleSetViewMode(target.view);
          return;
        case 'calendar':
          openRightDock('calendar');
          return;
        case 'account':
          handleSelectAccount(target.accountId);
          return;
        case 'lens':
          void useLensStore.getState().selectLens(target.lensId);
          handleSetViewMode('lenses');
          return;
        case 'filter':
          applySmartFilterQuery(filterToken(target.filter));
          return;
        case 'settings':
          setSettingsTab(target.tab);
          return;
        case 'inboxTab':
          // Leaving another view resets the inbox filters; the tab is set after.
          handleSetViewMode('inbox');
          handleSelectInboxTab(target.tab);
          return;
      }
    },
    [handleSetViewMode, openRightDock, handleSelectAccount, applySmartFilterQuery, handleSelectInboxTab],
  );

  // Chat "show in list": an `id:` search over the emails an answer cites. The
  // cited emails can sit in any category, and an open email would cover the
  // list, so reset both like a smart filter does.
  const handleShowChatEmailsInList = useCallback(
    (query: string) => {
      setSelectedCategories(new Set(VALID_CATEGORIES));
      setActiveTab(null);
      void selectEmail(null);
      handleApplySearch(query);
    },
    [handleApplySearch, selectEmail, setActiveTab, setSelectedCategories],
  );

  // A Lens row opens its email in the reading pane beside the table, the
  // same pane the inbox and the Tag Board use (attachments included).
  const handleOpenLensRow = useCallback(
    async (row: LensRow) => {
      try {
        const email = await api.getEmailById(row.accountId, row.emailId);
        setActiveTab(null);
        await selectEmail(email);
      } catch (err) {
        addLog('error', 'system', `Could not open the email of the Lens row: ${errorText(err)}`);
      }
    },
    [addLog, selectEmail, setActiveTab],
  );

  // Expand from a Lens: the inbox's own reader takes the open email. The
  // inbox filters reset as on any switch to the inbox, but unlike the sidebar
  // switch the email stays open, also in the full-width layout.
  const navigateToEmail = useEmailStore((s) => s.navigateToEmail);
  // The email may live in another account, folder or category than the inbox
  // last shown (a Lens spans them): open the list it is in, as the
  // Attachments view does.
  const handleExpandToInbox = useCallback(() => {
    if (!selectedEmail) return;
    clearSearchQuery();
    clearActiveFilter();
    setViewMode('inbox');
    void navigateToEmail(selectedEmail.accountId, selectedEmail.id);
  }, [selectedEmail, clearSearchQuery, clearActiveFilter, navigateToEmail]);

  const handleViewAttachmentEmail = useCallback(
    async (accountId: string, emailId: string) => {
      // The email lives in the attachment's own account, which in "All
      // accounts" may not be the effective one; the sidebar stays unified.
      clearActiveFilter();
      clearSearchQuery();
      setViewMode('inbox');
      navigateToEmail(accountId, emailId);
    },
    [clearActiveFilter, clearSearchQuery, navigateToEmail],
  );

  const handleCreateAttachmentRule = useCallback(
    (prefill: RulePrefill) => {
      // Build a sensible rule name from the sender
      const name = prefill.senderName || prefill.senderEmail.split('@')[0];
      setRulePrefill({
        name: `${name} attachments`,
        senderEmailPattern: prefill.senderEmail,
        subjectPattern: prefill.subject ? `*${prefill.subject}*` : '',
      });
      // The rule belongs to the email's account, not the effective one.
      setAttachmentRuleAccountFromEmail(prefill.accountId);
      setIsRuleModalOpen(true);
    },
    [setAttachmentRuleAccountFromEmail],
  );

  const handleChatAboutThread = useCallback(
    async (email: Email) => {
      if (!aiEnabled) {
        addLog('error', 'ai', 'Enable AI to chat about a thread');
        return;
      }
      try {
        addLog('info', 'ai', `Preparing chat for thread "${email.subject || '(no subject)'}"`);
        await useChatStore.getState().createConversationFromThread(email.accountId, email.threadId);
        // Scope the chat view to the email's own account (essential in "All
        // accounts" mode where chatAccountOverride may point at a different
        // account, which would trigger ChatView's selectAccount and replace
        // the freshly seeded thread conversation).
        setChatAccountOverride(email.accountId);
        setViewMode('chat');
      } catch (e) {
        addLog('error', 'ai', `Failed to start thread chat: ${errorText(e)}`);
      }
    },
    [aiEnabled, addLog],
  );

  const handleSelectCategories = useCallback(
    (categories: Set<EmailCategory>) => {
      setSelectedCategories(new Set(categories));
      if (categories.size === 1) {
        const only = Array.from(categories)[0];
        setInboxActiveTab({ kind: 'category', category: only });
      } else {
        setInboxActiveTab({ kind: 'all' });
      }
    },
    [setSelectedCategories, setInboxActiveTab],
  );

  const handleOpenVirtualCategoriesModal = useCallback((prefillTags?: TagCriterion[]) => {
    setVirtualCategoryPrefillTags(prefillTags && prefillTags.length > 0 ? prefillTags : undefined);
    setVirtualCategoriesModalOpen(true);
  }, []);

  // What the right-hand chat panel offers as ambient context: the thread or
  // PDF the main view is currently showing, or null everywhere else. Pure derivation —
  // see `deriveChatContext` for the precedence rules.
  const chatPanelContext = useMemo(
    () => deriveChatContext({ viewMode, activeTab, selectedEmail, selectedAttachment }),
    [viewMode, activeTab, selectedEmail, selectedAttachment],
  );

  // Header new-chat icon: start a fresh conversation and dock the panel in one
  // click, from anywhere in the app. Open the panel even if creating the
  // conversation fails — the panel's own empty state is a better place to see
  // the error than a silently ignored click.
  // Selecting ONE account in the sidebar re-points chat at it, so browsing an
  // account and chatting about it stay in step. Switching the list to "All
  // accounts" deliberately does NOT: chat cannot answer from every account, so
  // it keeps the concrete one it had (shown in its picker).
  // biome-ignore lint/correctness/useExhaustiveDependencies: keyed on the mail
  // selection changing, not on the override's own value.
  useEffect(() => {
    if (!isUnifiedMode(activeAccountId)) setChatAccountOverride(activeAccountId);
  }, [activeAccountId]);

  const chatAccountId = chatAccountOverride ?? effectiveAccountId;

  // The other direction: retargeting chat drags the list along, EXCEPT in
  // unified mode where the list stays as the user left it (see
  // `planChatAccountChange`).
  const handleChatAccountChange = useCallback(
    (nextAccountId: string) => {
      const plan = planChatAccountChange(nextAccountId, activeAccountId);
      setChatAccountOverride(plan.chatAccountId);
      if (plan.mailAccountId) setActiveAccount(plan.mailAccountId);
    },
    [activeAccountId, setActiveAccount],
  );

  const handleNewChat = useCallback(async () => {
    if (viewMode === 'chat') setViewMode('inbox');
    openRightDock('chat');
    if (!effectiveAccountId) return;
    try {
      await useChatStore.getState().createConversation(effectiveAccountId);
    } catch (e) {
      addLog('error', 'ai', `Failed to start a new chat: ${errorText(e)}`);
    }
  }, [viewMode, effectiveAccountId, openRightDock, addLog]);

  const handleAddAccount = async (syncFromTimestamp: number | null) => {
    const provider = pendingOAuthProvider;
    const providerLabel = provider === 'outlook' ? 'Outlook' : 'Gmail';
    setAddAccountError(null);
    try {
      addLog('info', 'account', `Adding ${providerLabel} account...`);
      const account = await addAccount(provider, syncFromTimestamp);
      addLog('success', 'account', `Account added: ${account.email}`);
      setIsAddAccountOpen(false);
    } catch (error) {
      const msg = errorText(error);
      addLog('error', 'account', `Failed to add account: ${msg}`);
      console.error('Failed to add account:', error);
      setAddAccountError(msg);
      // Keep the modal open so the user sees the error; they can retry or cancel.
      throw error;
    }
  };

  const handleImapAccountAdded = (account: import('@/types').Account) => {
    registerImapAccount(account);
    addLog('success', 'account', `IMAP account added: ${account.email}`);
    setIsAddImapAccountOpen(false);
  };

  const handleSync = async () => {
    if (!activeAccountId) return;
    // Skip the network round-trip when we know we're offline — the request
    // would fail and the user would see a misleading "Sync failed: ..."
    // error in the log instead of the offline banner.
    if (!useConnectivityStore.getState().isOnline) {
      addLog('info', 'sync', 'Sync skipped — currently offline.');
      return;
    }
    try {
      if (isUnified) {
        const toSync = accounts.filter((a) => a.enabled).map((a) => a.id);
        if (toSync.length === 0) return;
        addLog('info', 'sync', `Manual sync started for ${toSync.length} account${toSync.length > 1 ? 's' : ''}`);
        await syncAllAccounts(toSync);
      } else {
        const accountEmail = accounts.find((a) => a.id === activeAccountId)?.email;
        addLog('info', 'sync', `Manual sync started for ${accountEmail ?? 'account'}`);
        await syncAccount(activeAccountId);
      }
    } catch (error) {
      addLog('error', 'sync', `Sync failed: ${error}`);
      console.error('Sync failed:', error);
    }
  };

  const rightDockState = {
    aiEnabled,
    calendarAvailable: calendarPanelAvailable,
    panelOpen: isRightDockOpen,
    content: rightDockContent,
    fullChatView: viewMode === 'chat',
    fullCalendarView: viewMode === 'calendar',
  };
  const rightDock = rightDockMode(rightDockState);
  const isChatPanelOpen = rightDock.kind === 'panel' && rightDock.content === 'chat';
  const isCalendarPanelOpen = rightDock.kind === 'panel' && rightDock.content === 'calendar';
  // The widths the columns are drawn at; the saved ones come back with the space.
  const columns = fitColumns(
    {
      sidebar: sidebarWidth,
      list: isEmailListView(viewMode) && inboxLayout === 'split' && !isInboxCollapsed ? listWidth : null,
    },
    columnSpace,
  );

  // Reading pane beside a list that is not the inbox (Tag Board, Lenses).
  // Shrinkable on purpose: with the chat panel also docked, a
  // `flex-shrink-0` pane would squeeze the list to nothing. The floor keeps
  // the pane itself usable.
  const sideReadingPane = (selectedEmail || activeTab) && (
    <ReadingPane
      threadEmails={threadEmails}
      isLoading={isLoadingThread}
      selectedEmail={selectedEmail}
      tabs={tabs}
      activeTabId={activeTabId}
      activeTab={activeTab}
      accounts={accounts}
      activeAccountId={queryAccountId}
      onSelectMainTab={() => setActiveTab(null)}
      onSelectTab={setActiveTab}
      onCloseTab={closeTab}
      onCloseMain={() => void selectEmail(null)}
      onExpand={viewMode === 'lenses' ? handleExpandToInbox : undefined}
      onChatAboutThread={aiEnabled ? handleChatAboutThread : undefined}
      className="flex w-[42%] min-w-[20rem] max-w-[46rem] flex-col border-l border-gray-200 overflow-hidden"
    />
  );

  return (
    <div className="flex flex-col h-screen bg-gray-50">
      {onboardingCompleted === false && (
        <OnboardingWizard
          currentLayout={inboxLayout}
          onChangeLayout={handleChangeLayout}
          onComplete={handleOnboardingComplete}
          initialStep={wizardStep}
          setupError={onboardingSetupError}
          onRetrySetup={() => void prepareFreshInstall()}
        />
      )}
      <OfflineBanner />
      <MeetingReminderBanner />
      <ErrorBanner
        message={displayError}
        accountEmail={displayErrorAccountEmail}
        onDismiss={clearError}
        onReauthenticate={signInAgainPlan.kind === 'none' ? undefined : handleReauthenticate}
      />

      <div className="flex flex-1 overflow-hidden">
        <Sidebar
          sidebarDensity={sidebarDensity}
          accounts={accounts}
          activeAccount={activeAccount}
          isUnifiedActive={isUnified}
          onSelectAccount={handleSelectAccount}
          onAddAccount={() => setIsAddAccountPickerOpen(true)}
          onMoveAccountUp={moveAccountUp}
          onMoveAccountDown={moveAccountDown}
          onToggleAccountEnabled={setAccountEnabled}
          onSync={handleSync}
          onCompose={() => setIsComposeOpen(true)}
          onGiveFeedback={handleGiveFeedback}
          onOpenSearch={() => setIsSearchOpen(true)}
          onOpenAccountSettings={(id) => setAccountSettingsAccountId(id)}
          onOpenAppSettings={() => setSettingsTab('appearance')}
          isSyncing={isSyncing}
          viewMode={viewMode}
          onOpenChatView={() => setViewMode('chat')}
          onSetViewMode={handleSetViewMode}
          smartFilters={smartFilters}
          activeFilter={activeFilter}
          isLoadingFilters={isLoadingFilters}
          onToggleFilter={handleToggleSmartFilter}
          onAppendFilter={handleAppendSmartFilter}
          onClearFilter={clearSearchQuery}
          onPinFilter={handlePinFilter}
          onUnpinFilter={handleUnpinFilter}
          onRemoveFilter={handleRemoveFilter}
          onRefreshFilters={forceRefreshFilters}
          isFilterPinned={isFilterPinned}
          tasksEnabled={tasksEnabled}
          memoriesEnabled={memoriesEnabled}
          lensesEnabled={lensesEnabled}
          skillsEnabled={skillsEnabled}
          sharedDocsEnabled={sharedDocsEnabled}
          calendarEntry={calendarPanelAvailable}
          calendarActive={viewMode === 'calendar' || isCalendarPanelOpen}
          onOpenCalendarPanel={() => openRightDock('calendar')}
          onSelectLens={(lensId) => {
            // Selecting a lens in the sidebar: fire the store action so the
            // Lenses view picks it up (it already subscribes to activeLensId),
            // then switch the view mode.
            void useLensStore.getState().selectLens(lensId);
            handleSetViewMode('lenses');
          }}
          width={columns.sidebar}
        />
        <ColumnResizeHandle
          spec={SIDEBAR_COLUMN}
          width={columns.sidebar}
          roomToGrow={columnRoomToGrow}
          onCommit={setSidebarWidth}
          label={t('common:layout.resizeSidebar')}
          title={t('common:layout.resizeHint')}
        />

        {/* `min-w-0` is load-bearing: a flex item defaults to min-width:auto,
            which refuses to shrink below its content's min-content width. With
            the chat panel docked alongside, that made this column overflow and
            clip its own right edge (hiding the inbox toolbar buttons) instead
            of narrowing. */}
        <main ref={mainRef} className="flex flex-1 min-w-0 overflow-hidden">
          {viewMode === 'contacts' ? (
            // Per-account views wrap in a column with the unified-mode scope
            // chip on top (self-gating — renders nothing outside All accounts).
            <div className="flex flex-col flex-1 overflow-hidden">
              <UnifiedScopeBar accountId={effectiveAccountId} />
              <ContactsView
                accountId={effectiveAccountId}
                onComposeTo={(address) => {
                  setComposePrefillTo([address]);
                  setIsComposeOpen(true);
                }}
                onViewEmailsFrom={(address) => {
                  setViewMode('inbox');
                  clearSearchQuery();
                  handleToggleSmartFilter({ type: 'sender', value: address });
                }}
              />
            </div>
          ) : viewMode === 'drafts' ? (
            <div className="flex flex-col flex-1 overflow-hidden">
              <UnifiedScopeBar accountId={effectiveAccountId} />
              <DraftsView
                accountId={effectiveAccountId}
                accounts={accounts}
                syncProgress={syncProgress}
                onOpenComposeTab={async (draft) => {
                  // Compose tabs render inside the inbox/mail pane, not the drafts
                  // view — switch back so the opened tab is actually visible.
                  setViewMode('inbox');
                  // Open what the provider has: a draft edited in Gmail would
                  // otherwise open with the row this list rendered.
                  const fresh = await freshDraftToOpen(draft);
                  openComposeTab(
                    fresh.accountId,
                    fresh.toAddresses,
                    fresh.subject,
                    fresh.bodyHtml ?? plainTextToHtml(fresh.body),
                    {
                      draftId: fresh.id,
                      ccAddresses: fresh.ccAddresses,
                      bccAddresses: fresh.bccAddresses,
                      attachments: fresh.attachments,
                      // A reply draft is sent as a reply, threaded on its message.
                      replyToEmailId: fresh.emailId ?? undefined,
                    },
                  );
                }}
              />
            </div>
          ) : viewMode === 'scheduled' ? (
            <div className="flex flex-col flex-1 overflow-hidden">
              <UnifiedScopeBar accountId={effectiveAccountId} />
              <ScheduledView accountId={queryAccountId} accounts={accounts} />
            </div>
          ) : viewMode === 'chat' ? (
            // Chat conversations are hard-scoped to one account; in unified
            // mode they fall back to the first enabled account. ChatView
            // renders its own scope chip (chat-specific hint).
            <ChatView
              accountId={chatAccountId}
              onAccountChange={handleChatAccountChange}
              onNavigateToInbox={() => setViewMode('inbox')}
              onShowEmailsInList={handleShowChatEmailsInList}
              onOpenAiSettings={() => setSettingsTab('ai')}
            />
          ) : viewMode === 'tasks' && tasksEnabled ? (
            <div className="flex flex-col flex-1 overflow-hidden">
              <UnifiedScopeBar accountId={effectiveAccountId} />
              <TasksPanel accountId={effectiveAccountId} />
            </div>
          ) : viewMode === 'memory' && memoriesEnabled ? (
            <div className="flex flex-col flex-1 overflow-hidden">
              <UnifiedScopeBar accountId={effectiveAccountId} />
              <MemoryView accountId={effectiveAccountId} />
            </div>
          ) : viewMode === 'skills' && skillsEnabled ? (
            <SkillsView />
          ) : viewMode === 'documents' && sharedDocsEnabled ? (
            <div className="flex flex-col flex-1 overflow-hidden">
              <UnifiedScopeBar accountId={effectiveAccountId} />
              <DocumentsView accountId={effectiveAccountId} />
            </div>
          ) : viewMode === 'lenses' && lensesEnabled ? (
            <>
              <LensesView
                onCreateWithChat={(prompt) => {
                  void handleNewChat().then(() => useChatStore.getState().prefillInput(prompt));
                }}
                onOpenRow={(row) => void handleOpenLensRow(row)}
                selectedEmailId={selectedEmail?.id ?? null}
              />
              {sideReadingPane}
            </>
          ) : viewMode === 'tagboard' && aiEnabled ? (
            // The board is a list surface like the inbox: it owns the left
            // pane and hands the selected thread to the same EmailView. Both
            // queries behind it accept the unified scope, so no scope bar.
            <>
              <TagBoardView
                accountId={activeAccountId}
                selectedEmailId={selectedEmail?.id ?? null}
                onSelectEmail={(email) => {
                  setActiveTab(null);
                  void selectEmail(email);
                }}
                onOpenTagInInbox={(tagType, tagValue) => handleToggleSmartFilter({ type: tagType, value: tagValue })}
                onOpenClassificationSettings={() => setSettingsTab('classification')}
                onNewChat={aiEnabled ? () => void handleNewChat() : undefined}
                tagType={tagBoardType}
                onChangeTagType={setTagBoardType}
                density={tagBoardDensity}
                onChangeDensity={setTagBoardDensity}
                savedRange={tagBoardRange}
                onChangeSavedRange={setTagBoardRange}
                cardActions={{
                  onAddSenderFilter: addSenderAsFilter,
                  onHideSenderFromFilters: handleHideSenderFromFilters,
                  onCreateAttachmentRule: handleCreateAttachmentRule,
                  onCreateClassificationRule: (prefill) => {
                    setClassificationRulePrefill(prefill);
                    setSettingsTab('classification');
                  },
                  onOpenInTab: openTab,
                  onChatAboutThread: aiEnabled ? handleChatAboutThread : undefined,
                }}
              />
              {sideReadingPane}
            </>
          ) : viewMode === 'dashboard' ? (
            <Dashboard accounts={accounts} onOpenAccountSettings={(id) => setAccountSettingsAccountId(id)} />
          ) : viewMode === 'calendar' ? (
            // The calendar renders its own account selector (with "All
            // accounts"), so no UnifiedScopeBar here.
            <CalendarView
              accounts={accounts}
              defaultAccountId={effectiveAccountId}
              onOpenSettings={() => setSettingsTab('calendar')}
            />
          ) : isEmailListView(viewMode) ? (
            // biome-ignore lint/complexity/noUselessFragments: IIFE result needs a fragment wrapper for the ternary
            <>
              {(() => {
                // Which thread is shown, and what "close" means in each layout,
                // now live in ReadingPane — see that component.
                // "Open in tab" only makes sense when viewing the main (non-tab) email.
                const handleOpenInTab = !activeTab && selectedEmail ? () => openTab(selectedEmail) : undefined;
                const hasEmailToShow = activeTab !== null || selectedEmail !== null;

                const handleInboxSelect = (email: Email, opts?: { auto?: boolean }) => {
                  setActiveTab(null);
                  selectEmail(email, undefined, { markRead: !opts?.auto });
                };

                const emailPane = (
                  <ReadingPane
                    threadEmails={threadEmails}
                    isLoading={isLoadingThread}
                    selectedEmail={selectedEmail}
                    tabs={tabs}
                    activeTabId={activeTabId}
                    activeTab={activeTab}
                    accounts={accounts}
                    // null in unified mode → EmailView's own fallback picks
                    // the thread's latest email's account as the reply-from.
                    activeAccountId={queryAccountId}
                    onSelectMainTab={() => setActiveTab(null)}
                    onSelectTab={setActiveTab}
                    onCloseTab={closeTab}
                    onCloseMain={() => void selectEmail(null)}
                    fullWidth={inboxLayout === 'full-width'}
                    onOpenInTab={handleOpenInTab}
                    onChatAboutThread={aiEnabled ? handleChatAboutThread : undefined}
                  />
                );

                const inboxList = isInboxCollapsed ? (
                  <button
                    onClick={() => setIsInboxCollapsed(false)}
                    title={t('modal:inbox.expand')}
                    className="w-8 flex-shrink-0 border-r border-gray-200 bg-white flex items-start justify-center pt-4 text-gray-400 hover:text-gray-600 hover:bg-gray-50 transition-colors"
                  >
                    <svg className="h-4 w-4" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={2}>
                      <path d="M6 3l5 5-5 5" strokeLinecap="round" strokeLinejoin="round" />
                    </svg>
                  </button>
                ) : (
                  <Inbox
                    emails={emails}
                    isLoading={emailsLoading || accountsLoading}
                    isSyncing={isSyncing}
                    syncProgress={syncProgress}
                    isLoadingMore={isLoadingMore}
                    hasMore={hasMore}
                    selectedEmailId={inboxLayout === 'split' ? (selectedEmail?.id ?? null) : null}
                    disableAutoSelect={inboxLayout === 'full-width'}
                    fullWidth={inboxLayout === 'full-width'}
                    width={columns.list ?? listWidth}
                    onSelectEmail={handleInboxSelect}
                    onLoadMore={loadMore}
                    onRetry={retryEmails}
                    onAddSenderFilter={addSenderAsFilter}
                    onHideSenderFromFilters={handleHideSenderFromFilters}
                    onCreateAttachmentRule={handleCreateAttachmentRule}
                    onCreateClassificationRule={(prefill) => {
                      setClassificationRulePrefill(prefill);
                      setSettingsTab('classification');
                    }}
                    selectedCategories={selectedCategories}
                    onSelectCategories={handleSelectCategories}
                    showCategoryFilter={showInboxCategoryFilter}
                    availableCategories={availableCategories ?? undefined}
                    activeTab={resolvedInboxTab}
                    onSelectTab={handleSelectInboxTab}
                    virtualCategories={scopedVirtualCategories}
                    tabUnreadCounts={viewMode === 'inbox' ? inboxTabUnreadCounts : undefined}
                    onManageVirtualCategories={handleOpenVirtualCategoriesModal}
                    tagSuggestions={smartFilters}
                    selectedTagChips={selectedTagChips}
                    onToggleTagChip={toggleTagChip}
                    onClearTagChips={clearTagChips}
                    tagBarOpen={tagBarOpen}
                    onToggleTagBar={toggleTagBar}
                    showTagFilterControls={viewMode === 'inbox'}
                    onCollapse={inboxLayout === 'split' ? () => setIsInboxCollapsed(true) : undefined}
                    // One header button: re-dock the closed panel (keeping its
                    // conversation), or start a fresh chat while it is open.
                    onNewChat={
                      aiEnabled
                        ? isChatPanelOpen
                          ? () => void handleNewChat()
                          : () => openRightDock('chat')
                        : undefined
                    }
                    onOpenInTab={openTab}
                    onChatAboutThread={aiEnabled ? handleChatAboutThread : undefined}
                    accountName={isUnified ? t('sidebar:allAccounts') : activeAccount?.name || activeAccount?.email}
                    title={mailboxTitle(
                      viewMode,
                      isUnified ? t('sidebar:allAccounts') : activeAccount?.name || activeAccount?.email,
                      (key) => t(key as 'sidebar:inbox'),
                    )}
                    isChatPanelOpen={isChatPanelOpen}
                    accountId={activeAccountId}
                    onSearch={handleApplySearch}
                    onSync={() => void handleSync()}
                  />
                );

                if (inboxLayout === 'full-width') {
                  // Keep the inbox mounted (hidden) so its state — loaded pages,
                  // filters, virtualizer measurements — survives going back.
                  //
                  // NOTE: `hidden` is display:none, which does NOT preserve
                  // scroll position. The browser resets the scroll container's
                  // scrollTop to 0 and fires no scroll event, which also strands
                  // the row virtualizer on a stale offset (the "blank band above
                  // the rows after Back" bug). VirtualEmailList saves and
                  // restores the position itself — see src/lib/scrollRestore.ts.
                  return (
                    <>
                      <div className={hasEmailToShow ? 'hidden' : 'contents'}>{inboxList}</div>
                      {hasEmailToShow && emailPane}
                    </>
                  );
                }

                // Split layout: inbox list + email pane side by side, with a
                // handle to resize the list (not while it is collapsed).
                return (
                  <>
                    {inboxList}
                    {!isInboxCollapsed && (
                      <ColumnResizeHandle
                        spec={LIST_COLUMN}
                        width={columns.list ?? listWidth}
                        roomToGrow={columnRoomToGrow}
                        onCommit={setListWidth}
                        label={t('common:layout.resizeList')}
                        title={t('common:layout.resizeHint')}
                      />
                    )}
                    {emailPane}
                  </>
                );
              })()}
            </>
          ) : (
            <div className="flex flex-col flex-1">
              <AttachmentToolbar
                queryAccountId={queryAccountId}
                totalCount={attachmentTotalCount}
                selectedTag={selectedTag}
                availableTags={availableTags}
                checkedCount={checkedIds.size}
                allChecked={isAllChecked(checkedIds, attachmentTotalCount)}
                isSelectingAll={isSelectingAllAttachments}
                onSetSelectedTag={setSelectedTag}
                onToggleCheckAll={toggleSelectAll}
                onClearChecked={clearChecked}
                checkedIds={checkedIds}
                onOpenRules={() => setIsRuleModalOpen(true)}
                suggestionCount={attachmentRuleSuggestions.length}
              />
              <div className="flex flex-1 overflow-hidden">
                <AttachmentList
                  attachments={attachments}
                  selectedAttachment={selectedAttachment}
                  selectedTag={selectedTag}
                  getAccountBadge={getAttachmentAccountBadge}
                  checkedIds={checkedIds}
                  isLoading={isLoadingAttachments}
                  isLoadingMore={isLoadingMoreAttachments}
                  hasMore={hasMoreAttachments}
                  listError={attachmentListError}
                  onRetry={retryAttachments}
                  onSelectAttachment={selectAttachment}
                  onToggleChecked={toggleChecked}
                  onLoadMore={loadMoreAttachments}
                  onOpenRules={() => setIsRuleModalOpen(true)}
                />
                <AttachmentViewer
                  attachment={selectedAttachment}
                  onViewEmail={handleViewAttachmentEmail}
                  accountLabel={
                    isUnified && selectedAttachment ? accountEmailById.get(selectedAttachment.accountId) : undefined
                  }
                />
              </div>
            </div>
          )}
        </main>

        {/* Right dock: the chat panel (gated on the master AI switch like
            every other AI surface, and suppressed while the full-page chat is
            open so the same conversation isn't rendered twice) or the calendar
            agenda (suppressed while the full calendar view is open; docked
            only when the user opened it, or in place of a full-page chat).
            Collapsed, it leaves a rail — chat button, calendar button below
            it — to reopen either from any view. */}
        {rightDock.kind === 'rail' && <RightDockRail buttons={railButtons(rightDockState)} onOpen={openRightDock} />}
        {rightDock.kind === 'panel' && (
          <RightDock>
            {rightDock.content === 'chat' ? (
              <ChatPanel
                accountId={chatAccountId}
                onAccountChange={handleChatAccountChange}
                context={chatPanelContext}
                onClose={closeRightDock}
                onExpand={() => {
                  closeRightDock();
                  setViewMode('chat');
                }}
                onNavigateToInbox={() => setViewMode('inbox')}
                onShowEmailsInList={handleShowChatEmailsInList}
                onOpenAiSettings={() => setSettingsTab('ai')}
              />
            ) : (
              <CalendarPanel
                accounts={accounts}
                defaultAccountId={effectiveAccountId}
                onClose={closeRightDock}
                onOpenFullCalendar={() => {
                  closeRightDock();
                  setViewMode('calendar');
                }}
                onOpenSettings={() => setSettingsTab('calendar')}
              />
            )}
          </RightDock>
        )}
      </div>

      <LogPanel onOpenAiSettings={() => setSettingsTab('ai')} />
      <ToastHost />
      <ShortcutHelpModal />
      <ReleaseNotesDialog onboardingCompleted={onboardingCompleted} />
      <SenderDialogs />

      {isSearchOpen && (
        <SearchBar
          accountId={queryAccountId}
          view={isEmailListView(viewMode) ? viewModeToMailbox(viewMode) : 'inbox'}
          paletteItems={paletteItems}
          onNavigate={runPaletteTarget}
          onSelectEmail={handleSearchSelect}
          onApplySearch={handleApplySearch}
          onClose={() => setIsSearchOpen(false)}
        />
      )}

      {isAddAccountPickerOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50">
          <div className="bg-neutral-900 border border-neutral-700 rounded-lg w-80 p-6 shadow-xl">
            <h2 className="text-lg font-semibold text-white mb-4">{t('modal:addAccount.title')}</h2>
            <p className="text-sm text-neutral-400 mb-4">{t('modal:addAccount.subtitle')}</p>
            <div className="space-y-3">
              <button
                className="w-full px-4 py-3 rounded bg-neutral-800 border border-neutral-600 text-white text-sm hover:bg-neutral-700 transition-colors text-left"
                onClick={() => {
                  setPendingOAuthProvider('gmail');
                  setIsAddAccountPickerOpen(false);
                  setIsAddAccountOpen(true);
                }}
              >
                <span className="font-medium">{t('modal:addAccount.gmail')}</span>
                <span className="block text-xs text-neutral-400 mt-0.5">{t('modal:addAccount.gmailHint')}</span>
              </button>
              <button
                className="w-full px-4 py-3 rounded bg-neutral-800 border border-neutral-600 text-white text-sm hover:bg-neutral-700 transition-colors text-left"
                onClick={() => {
                  setPendingOAuthProvider('outlook');
                  setIsAddAccountPickerOpen(false);
                  setIsAddAccountOpen(true);
                }}
              >
                <span className="font-medium">{t('modal:addAccount.outlook')}</span>
                <span className="block text-xs text-neutral-400 mt-0.5">{t('modal:addAccount.outlookHint')}</span>
              </button>
              <button
                className="w-full px-4 py-3 rounded bg-neutral-800 border border-neutral-600 text-white text-sm hover:bg-neutral-700 transition-colors text-left"
                onClick={() => {
                  setIsAddAccountPickerOpen(false);
                  setIsAddImapAccountOpen(true);
                }}
              >
                <span className="font-medium">{t('modal:addAccount.imap')}</span>
                <span className="block text-xs text-neutral-400 mt-0.5">{t('modal:addAccount.imapHint')}</span>
              </button>
            </div>
            <button
              className="mt-4 w-full px-4 py-2 rounded bg-neutral-700 text-neutral-300 text-sm hover:bg-neutral-600 transition-colors"
              onClick={() => setIsAddAccountPickerOpen(false)}
            >
              {t('modal:addAccount.cancel')}
            </button>
          </div>
        </div>
      )}

      {isAddAccountOpen && (
        <AddAccountModal
          isSubmitting={accountsLoading}
          onClose={() => {
            setAddAccountError(null);
            setIsAddAccountOpen(false);
          }}
          onConfirm={handleAddAccount}
          providerLabel={pendingOAuthProvider === 'outlook' ? 'Outlook' : 'Gmail'}
          warningMessage={addAccountError ?? undefined}
        />
      )}

      {isAddImapAccountOpen && (
        <AddImapAccountModal onSuccess={handleImapAccountAdded} onCancel={() => setIsAddImapAccountOpen(false)} />
      )}

      {isRuleModalOpen && attachmentRulesAccountId && attachmentNewRuleAccountId && (
        <RuleManagementModal
          rules={attachmentRules}
          accounts={attachmentRuleAccounts}
          defaultAccountId={attachmentNewRuleAccountId}
          prefill={rulePrefill}
          onClose={() => {
            setIsRuleModalOpen(false);
            setRulePrefill(null);
            setAttachmentRuleAccountFromEmail(null);
          }}
          onCreateRule={createAttachmentRule}
          onUpdateRule={updateAttachmentRule}
          onDeleteRule={deleteAttachmentRule}
          suggestions={attachmentRuleSuggestions}
          suggestionsLoading={attachmentSuggestionsLoading}
          dismissedSuggestions={dismissedAttachmentRuleSuggestions}
          onRestoreSuggestion={restoreAttachmentRuleSuggestion}
          onRefreshSuggestions={refreshAttachmentRuleSuggestions}
          onDismissSuggestion={dismissAttachmentRuleSuggestion}
          onAcceptSuggestion={acceptAttachmentRuleSuggestion}
        />
      )}

      <ResearchExitDialog />

      {accountSettingsAccount && (
        <AccountSettingsDialog
          account={accountSettingsAccount}
          onClose={() => setAccountSettingsAccountId(null)}
          onSaved={async () => {
            setAccountSettingsAccountId(null);
            const id = accountSettingsAccountId;
            await fetchAccounts();
            // Trigger a refetch of the active account's synced categories so
            // the inbox filter chips reflect the new selection without a reload.
            useAccountStore.getState().bumpAccountSettingsVersion();
            if (id) {
              addLog('info', 'sync', 'Settings saved. Starting sync...');
              try {
                await syncAccount(id);
              } catch (e) {
                addLog('error', 'sync', `Sync failed: ${e}`);
              }
            }
          }}
          onToggleEnabled={async (enabled) => {
            await setAccountEnabled(accountSettingsAccountId!, enabled);
            await fetchAccounts();
          }}
          onDelete={async () => {
            const id = accountSettingsAccountId!;
            addLog('info', 'account', `Deleting account...`);
            await removeAccount(id);
            setAccountSettingsAccountId(null);
            addLog('success', 'account', 'Account deleted.');
          }}
        />
      )}

      {isComposeOpen && newMessageAccount && (
        <ComposeModal
          accounts={accounts}
          defaultAccountId={newMessageAccount}
          defaultToRecipients={composePrefillTo}
          onClose={() => {
            setIsComposeOpen(false);
            setComposePrefillTo(undefined);
          }}
          onMaximize={(state) => {
            setIsComposeOpen(false);
            setComposePrefillTo(undefined);
            setViewMode('inbox');
            openComposeTab(state.accountId, state.toAddresses, state.subject, state.bodyHtml, {
              draftId: state.draftId,
              ccAddresses: state.ccAddresses,
              bccAddresses: state.bccAddresses,
              // Files the modal stored for the draft: the tab keeps saving them.
              attachments: state.draftFiles.map((file) => ({
                id: '',
                draftId: state.draftId ?? '',
                filePath: file.filePath,
                filename: file.filename ?? '',
                mimeType: file.mimeType ?? '',
              })),
              fileAttachments: state.attachments,
            });
          }}
        />
      )}

      {virtualCategoriesModalOpen && (
        <VirtualCategoriesModal
          open={virtualCategoriesModalOpen}
          onClose={() => {
            setVirtualCategoriesModalOpen(false);
            setVirtualCategoryPrefillTags(undefined);
          }}
          initialTags={virtualCategoryPrefillTags}
          tagSuggestions={smartFilters}
          onCreated={(created) => {
            // When promoting checked tag chips into a permanent tab, switch straight to it.
            if (virtualCategoryPrefillTags && virtualCategoryPrefillTags.length > 0) {
              clearTagChips();
              handleSelectInboxTab({ kind: 'virtual', id: created.id });
            }
          }}
        />
      )}

      {settingsTab && (
        <SettingsDialog
          initialTab={settingsTab}
          activeAccountId={effectiveAccountId}
          accounts={accounts}
          currentLayout={inboxLayout}
          onChangeLayout={handleChangeLayout}
          sidebarDensity={sidebarDensity}
          onChangeSidebarDensity={setSidebarDensity}
          classificationPrefill={classificationRulePrefill}
          tasksEnabled={tasksEnabled}
          onChangeTasksEnabled={setTasksEnabled}
          memoriesEnabled={memoriesEnabled}
          onChangeMemoriesEnabled={setMemoriesEnabled}
          lensesEnabled={lensesEnabled}
          onChangeLensesEnabled={setLensesEnabled}
          onClose={() => {
            setSettingsTab(null);
            setClassificationRulePrefill(null);
          }}
        />
      )}
    </div>
  );
}

export default App;
