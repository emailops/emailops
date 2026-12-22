# Virtual categories and tag-filter chips

Tabs of the inbox built from the classifier's tags. They sit beside the provider's category
tabs, each with a count of unread conversations. A chip bar under the tabs filters the open
tab by tag, and a selection of chips can be saved as a tab.

## Sub-features

- `vc.tabs` a Gmail or Outlook account shows its provider tabs and then the virtual ones; an IMAP account, which has no provider categories, shows **All**, **Primary** and the virtual ones. A fresh install has one, **Newsletters** (`intent=newsletter`). With every virtual category off, an IMAP account shows no tabs.
- `vc.badges` every tab shows its unread conversations: nothing at 0, `99+` above 99. Each count follows the rules of its own tab, never the chips of the moment.
- `vc.manage` the **+** at the end of the tabs (`manage-virtual-categories-btn`) opens the manager: new, edit, On/Off, move, delete, templates. A thread is in the tab when any of its messages carries at least one of the tags (OR).
- `vc.hide-primary` **Hide matching threads from Primary** (on by default) takes those threads out of **Primary** only; **All** and the other provider tabs keep them.
- `vc.scope` a category applies to all accounts or to the ones ticked; **Also show in All accounts** decides whether the unified inbox shows it, with a banner naming its accounts (`virtual-category-accounts-banner`).
- `vc.company` with the tag type **Company** the value field suggests the companies of the mailbox (`vc-company-autocomplete`).
- `vc.chips` the funnel in the list header (`inbox-tag-filter-toggle`) opens the chip bar: OR inside one tag type, AND between types. **Save as tab** opens the manager with the chips filled in; **Clear** removes them.
- `vc.search` a search disables tabs and chips and covers every category.
- `vc.error` stored categories that do not load block every change (they would be overwritten): the pinned error offers **Retry** and **Reset to defaults**.

## How to get to it (user POV)

- Inbox of any account; the tabs are under the title. The **+** follows the last tab and the funnel is among the header buttons.
- ⌘K names the tabs too (`search.palette`): `news` + Enter opens **Newsletters**.

## Driving it with verify.sh

Preconditions: baseline; inbox of `demo-acct-work`, no search in the box. The tags come from the generator, so the DB says what each tab must list:

```sql
SELECT DISTINCT e.subject FROM emails e
WHERE e.account_id = 'demo-acct-work' AND e.mailbox = 'inbox' AND e.is_deleted = 0
  AND e.thread_id IN (SELECT x.thread_id FROM emails x JOIN email_tags t ON t.email_id = x.id
    WHERE x.account_id = 'demo-acct-work' AND x.mailbox NOT IN ('spam', 'trash') AND x.is_deleted = 0
      AND t.tag_type = 'intent' AND lower(t.tag_value) = 'complaint');
```

- Tabs → `$V wd js '[...document.querySelectorAll("[role=tab]")].map(t=>t.innerText)'` prints All (with the DB's unread conversations), Primary and Newsletters.
- Create → `$V wd click '[data-testid=manage-virtual-categories-btn]'`, `vc-new-btn`, type in `vc-name-input` and `vc-tag-value-input`, `vc-add-tag-btn`, `vc-save-btn` → the tab appears, `user_preferences.virtual_categories` holds it, its rows are the query's, and none of them is left in Primary.
- Chips → `$V wd click '[data-testid=inbox-tag-filter-toggle]'`, click a `tag-chip-<type>-<value>` → `aria-pressed="true"` and only threads with that tag; `clear-tag-chips-btn` brings the list back.
- Delete → `vc-delete-<id>` in the manager removes the row and the tab.

- Scope → in the manager, `vc-scope-selected-btn` and `vc-account-checkbox-<id>` limit a category to an account: its tab is missing from the other accounts, and in **All accounts** it lists only that account's threads under `virtual-category-accounts-banner`. With the tag type **Company** (`vc-tag-type-select`), `lumen` in the value field offers `lumenhealth`; Enter adds it.
- ⌘K → `news` + Enter makes **Newsletters** the active tab.

The sweep runs the six as `Categorías virtuales/*`.

## Gotchas

- `make verify` deletes the `virtual_categories` preference and sets `inbox_active_tab` to `all` before the sweep; a run by hand must leave them that way.
- The active tab is remembered between launches (`inbox_active_tab`): a list that looks short may only be on another tab.
- **Newsletters** is empty in the work account: the demo tags no thread there with `intent=newsletter`.
- Rows off the viewport are not in the DOM: compare the rows listed against the DB's set, not the counts.

| Case | Test kind |
|---|---|
| defaults, validation, limits, repair of a stored list, account scope | unit (`services::virtual_categories`) |
| OR inside a category, exclusions from Primary, chips, account isolation, snoozes, unread counts and their cap, query plan | unit on an in-memory DB (`db::emails::crud` `inbox_tag_filter_*`) |
| tab keys, visible tabs, fallback to All, filter per tab, refetch after classification, migration of the old preference | vitest (`inboxCategories`, `useInboxActiveTab`, `useInboxTabUnreadCounts`, `emailStore.inboxFilter`) |
| manager, chip bar, banner, badges, company suggestions, blocked after a failed load | vitest (`VirtualCategoriesModal`, `InboxTagFilterBar`, `Inbox.virtualCategories`) |
| command arguments and results | contract (`src/lib/apiContract/{inbox,ajustes}.api.test.ts`, which check every command of `emails.rs` and `preferences.rs`) |
| tabs and counts, ⌘K, one-account scope with company suggestions and banner, create + hide from Primary, chips + Save as tab, delete | e2e (`Categorías virtuales/*`) |
| integration with a provider | n/a: the tabs read local tags, nothing goes to the provider |
| eval | n/a: no model in the path; the tags' quality belongs to classification |
