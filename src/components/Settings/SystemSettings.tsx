import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { ToggleSwitch } from '@/components/common/ToggleSwitch';
import * as api from '@/lib/api';
import { errorText } from '@/lib/errors';
import { useLogStore } from '@/stores/logStore';
import { SettingsPanel } from './SettingsPanel';

/** Off only when "false"; read by `services/background_mode.rs`. */
const KEEP_RUNNING_PREF = 'keep_running_in_background';

/** Settings → System: background, sign-in and email links. */
export function SystemSettings() {
  const { t } = useTranslation(['settings']);
  const addLog = useLogStore((s) => s.addLog);
  const [state, setState] = useState<api.SystemIntegration | null>(null);
  const [error, setError] = useState<string | null>(null);

  const fail = useCallback(
    (err: unknown) => {
      setError(errorText(err));
      addLog('error', 'system', `System settings: ${errorText(err)}`);
    },
    [addLog],
  );

  const load = useCallback(() => api.getSystemIntegration().then(setState).catch(fail), [fail]);

  // The system may ask about the default mail app outside EmailOps: look again on return.
  useEffect(() => {
    void load();
    window.addEventListener('focus', load);
    return () => window.removeEventListener('focus', load);
  }, [load]);

  const change = async (next: Partial<api.SystemIntegration>, save: () => Promise<void>) => {
    setError(null);
    try {
      await save();
      setState((current) => current && { ...current, ...next });
    } catch (err) {
      fail(err);
    }
  };

  return (
    <SettingsPanel error={error}>
      {state && (
        <>
          {state.keepRunning !== null && (
            <ToggleSwitch
              checked={state.keepRunning}
              onChange={(keepRunning) =>
                void change({ keepRunning }, () => api.setPref(KEEP_RUNNING_PREF, String(keepRunning)))
              }
              label={t('settings:system.keepRunning')}
              description={t('settings:system.keepRunningHelp')}
              ariaLabel={t('settings:system.keepRunning')}
            />
          )}
          <ToggleSwitch
            checked={state.openAtLogin}
            onChange={(openAtLogin) => void change({ openAtLogin }, () => api.setOpenAtLogin(openAtLogin))}
            label={t('settings:system.openAtLogin')}
            description={t('settings:system.openAtLoginHelp')}
            ariaLabel={t('settings:system.openAtLogin')}
          />
          {state.defaultMailApp !== null && (
            <section>
              <h3 className="text-sm font-medium text-gray-800">{t('settings:system.emailLinks')}</h3>
              <p className="mt-0.5 text-xs text-gray-500">
                {state.defaultMailApp ? t('settings:system.emailLinksOn') : t('settings:system.emailLinksHelp')}
              </p>
              {!state.defaultMailApp && (
                <button
                  type="button"
                  data-testid="default-mail-app"
                  onClick={() => void change({}, () => api.requestDefaultMailApp().then(load))}
                  className="mt-2 rounded border border-gray-300 px-3 py-1.5 text-sm text-gray-700 hover:bg-gray-50"
                >
                  {t('settings:system.emailLinksButton')}
                </button>
              )}
            </section>
          )}
        </>
      )}
    </SettingsPanel>
  );
}
