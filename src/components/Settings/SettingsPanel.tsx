interface SettingsPanelProps {
  children: React.ReactNode;
  /**
   * Rendered above the scroll container, so it stays visible while the body
   * scrolls. This is where error banners belong — never at the bottom of the
   * scroll area, where the user has to scroll to discover the failure.
   */
  header?: React.ReactNode;
  /** The panel's error, pinned above the scroll container. */
  error?: string | null;
  /** The panel's success notice, pinned above the scroll container. */
  success?: string | null;
  /** A warning about what the panel shows, pinned above the scroll container. */
  warning?: string | null;
  /** Rendered below the scroll container, so it stays visible while the body scrolls. */
  footer?: React.ReactNode;
}

/**
 * Shared chrome for a Settings tab: a flex-column frame filling the dialog's
 * panel area, with the body in its own scroll container.
 *
 * Module-scoped by definition, which is the point: every panel used to inline
 * this markup, and the two that wrapped it in a local `Shell` component got a
 * new component identity on each render and remounted their whole subtree
 * (see "Component Identity & Remounts" in src/CLAUDE.md).
 */
export function SettingsPanel({ children, header, error, success, warning, footer }: SettingsPanelProps) {
  return (
    <div className="flex flex-col flex-1 min-h-0">
      {header}
      {error && (
        <div
          role="alert"
          className="flex-shrink-0 mx-6 mt-4 p-3 bg-red-50 border border-red-200 rounded text-red-700 text-sm"
        >
          {error}
        </div>
      )}
      {success && (
        <div
          role="status"
          className="flex-shrink-0 mx-6 mt-4 p-3 bg-green-50 border border-green-200 rounded text-green-700 text-sm"
        >
          {success}
        </div>
      )}
      {warning && (
        <div
          data-testid="settings-panel-warning"
          role="status"
          className="flex-shrink-0 mx-6 mt-4 p-3 bg-amber-50 border border-amber-200 rounded text-amber-800 text-sm"
        >
          {warning}
        </div>
      )}
      <div className="overflow-y-auto flex-1 px-6 py-5 space-y-6">{children}</div>
      {footer}
    </div>
  );
}
