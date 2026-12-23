// The Settings tabs, shared by the dialog and the cmd+k palette (which offers
// the same tabs the dialog shows).

export type SettingsTab =
  | 'appearance'
  | 'system'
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

// `needsAi`: the tab configures something that only exists with a model loaded,
// so it is hidden while the master AI switch is off. Junk is deliberately not
// one of them — the detector is local and model-free and scores every sync
// whether AI is on or not, so its settings must stay reachable.
export type TabSpec = { id: SettingsTab; experimental?: boolean; needsAi?: boolean };

// IDs only. Labels and descriptions are pulled from i18n (`settings.tabs.*`)
// at render time so they re-render on language switch without re-mounting
// the dialog.
export const ALL_TABS: TabSpec[] = [
  { id: 'appearance' },
  { id: 'system' },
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

/** The tabs the dialog shows: the `needsAi` ones only while AI is on. */
export function visibleSettingsTabs(aiEnabled: boolean): TabSpec[] {
  return aiEnabled ? ALL_TABS : ALL_TABS.filter((t) => !t.needsAi);
}
