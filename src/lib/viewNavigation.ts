import type { ViewMode } from '@/components/Sidebar/Sidebar';
import type { MailboxView } from '@/lib/api';
import type { InboxLayout } from '@/types';

/** Views that list one mailbox (or, for `starred`, one flag; for `snoozed`,
 *  the snoozed conversations) other than the inbox. */
const MAILBOX_VIEWS: readonly ViewMode[] = ['sent', 'spam', 'deleted', 'starred', 'archive', 'snoozed'];

/** The mailbox a list view shows; anything that is not a mailbox view is the inbox. */
export function viewModeToMailbox(mode: ViewMode): MailboxView {
  if (MAILBOX_VIEWS.includes(mode) || mode.startsWith('folder:')) return mode as MailboxView;
  return 'inbox';
}

export interface ViewChangePlan {
  /** Clear search query, active smart filter, and reset categories to primary. */
  resetInboxFilters: boolean;
  /** Close any open email/tab so the selected view's panel is visible. */
  closeOpenEmail: boolean;
}

/**
 * Views backed by a mailbox — these all render the same email list, just
 * scoped to inbox/sent/spam/deleted/a custom folder.
 */
export function isEmailListView(mode: ViewMode): boolean {
  return mode === 'inbox' || MAILBOX_VIEWS.includes(mode) || mode.startsWith('folder:');
}

/**
 * Views where an open email shows in a reading pane, so the conversation
 * shortcuts (reply, archive, Escape…) act on it: the mail lists, and the Tag
 * Board and Lenses, which open an email beside their own content.
 */
export function showsReadingPane(mode: ViewMode): boolean {
  return isEmailListView(mode) || mode === 'tagboard' || mode === 'lenses';
}

/**
 * Pure planner for a sidebar view switch. In full-width layout the email pane
 * replaces the list, so any open email must be closed for the chosen view to show.
 * Lenses shows the reading pane only for a row the user opens there, so an
 * email left open elsewhere closes too.
 *
 * Filters reset for every mailbox-backed view, not just the inbox: what a
 * smart filter or search query lists depends on the view it runs in, so
 * keeping one alive across a switch would quietly change what it means.
 */
export function planViewChange(mode: ViewMode, layout: InboxLayout): ViewChangePlan {
  return {
    resetInboxFilters: isEmailListView(mode),
    closeOpenEmail: layout === 'full-width' || mode === 'lenses',
  };
}

/**
 * Pure planner: which view to show after the user changes the account scope.
 *
 * Almost every view is hard-scoped to one account, so a switch returns to the
 * inbox. The tag board is the exception — its two queries (`get_tag_stats`,
 * `get_filtered_emails`) both take the scope directly and aggregate across
 * enabled accounts, so switching between one account and "All accounts" is an
 * operation *on* the board and should leave the user looking at it.
 */
export function planAccountSwitchView(current: ViewMode): ViewMode {
  return current === 'tagboard' ? 'tagboard' : 'inbox';
}

/** The view token the chat gets as context: the open Settings tab, else the
 *  open Lens (`lens/<id>`, so "this lens" resolves), else the main view. */
export function baseViewToken(settingsTab: string | null, viewMode: string, activeLensId: string | null): string {
  if (settingsTab) return `settings/${settingsTab}`;
  if (viewMode === 'lenses' && activeLensId) return `lens/${activeLensId}`;
  return `view/${viewMode}`;
}
