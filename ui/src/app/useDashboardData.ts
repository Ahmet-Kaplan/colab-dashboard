import { useCallback, useEffect, useRef, useState } from 'react';
import type { AppConfig, ColabSetupStatus, DashboardState, LanguageCode } from '../types/api';
import { cacheLanguage, initialLanguage } from '../lib/language';
import { translations } from '../i18n/translations';
import { formatUserError } from '../i18n/errorMessages';
import { checkColabSetup, getDashboardState, syncTutorialSha } from '../api/tauri';
import { TUTORIAL_SHA } from '../tour/tutorialSha';
import { normalizeDashboardState } from './dashboardState';
import type { ShowToast } from './useToast';

/**
 * The dashboard snapshot (`get_dashboard_state`) plus the bookkeeping every mutation shares:
 * `mutationEpochRef` lets a poll that started before a mutation discard its stale result, and
 * the config-save refs keep optimistic service-card edits from being reverted by a poll.
 */
export function useDashboardData(showToast: ShowToast) {
  const [state, setState] = useState<DashboardState | null>(null);
  const [usageLoading, setUsageLoading] = useState(true);
  const [setupStatus, setSetupStatus] = useState<ColabSetupStatus | null>(null);
  const [setupChecking, setSetupChecking] = useState(false);
  // Why the very first load failed. The toast region is not mounted before state exists, so the
  // boot screen shows this instead of a toast.
  const [bootError, setBootError] = useState<unknown>(null);
  const hasStateRef = useRef(false);

  const shaSyncedRef = useRef(false);
  const setupCheckedRef = useRef(false);
  const mutationEpochRef = useRef(0);
  // Service-card config edits are applied optimistically and saved serially; while any is in
  // flight, `desiredConfigRef` holds the cumulative config so rapid edits never drop each other.
  const desiredConfigRef = useRef<AppConfig | null>(null);
  const configSaveChainRef = useRef<Promise<unknown>>(Promise.resolve());
  const configSavesInFlightRef = useRef(0);

  const syncSetup = useCallback(async () => {
    setSetupChecking(true);
    try {
      const res = await checkColabSetup();
      if (res && typeof res === 'object' && 'cli_found' in res) {
        setSetupStatus(res);
      }
    } catch {
      // ignore setup probe error on startup
    } finally {
      setSetupChecking(false);
    }
  }, []);

  // Before settings load there is no config yet; fall back to the cached/browser language so the
  // boot screen isn't always Turkish.
  const [bootLanguage] = useState<LanguageCode>(() => initialLanguage());
  const language: LanguageCode = state?.config.language ?? bootLanguage;
  const t = translations[language];
  const tRef = useRef(t);
  tRef.current = t;

  // Keep the document language in step with the UI so screen readers pick the right voice and
  // CSS `text-transform: uppercase` follows Turkish casing rules (i → İ) only for Turkish.
  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);

  const loadedLanguage = state?.config.language;
  useEffect(() => {
    if (loadedLanguage) cacheLanguage(loadedLanguage);
  }, [loadedLanguage]);

  const syncState = useCallback(async (): Promise<DashboardState | null> => {
    const startEpoch = mutationEpochRef.current;
    try {
      const next = await getDashboardState();
      if (startEpoch !== mutationEpochRef.current) return null;
      // A poll that starts and finishes during a pending config save would revert the edit.
      if (configSavesInFlightRef.current > 0 && shaSyncedRef.current) return null;
      if (!shaSyncedRef.current) {
        shaSyncedRef.current = true;
        try {
          const syncedCfg = await syncTutorialSha(TUTORIAL_SHA);
          next.config = syncedCfg;
        } catch {
          // ignore if backend does not support sha sync yet
        }
        if (startEpoch !== mutationEpochRef.current) return null;
      }
      const normalized = normalizeDashboardState(next);
      hasStateRef.current = true;
      setBootError(null);
      setState(normalized);
      if (!setupCheckedRef.current && !next.config.onboarding_dismissed) {
        setupCheckedRef.current = true;
        void syncSetup();
      }
      if (
        next.usage.balance_cu != null ||
        next.usage.last_updated_at != null ||
        next.usage.last_refreshed_at != null
      ) {
        setUsageLoading(false);
      }
      return normalized;
    } catch (e) {
      if (!hasStateRef.current) {
        setBootError(e ?? new Error(''));
      } else if (startEpoch === mutationEpochRef.current) {
        const tt = tRef.current;
        const detail = formatUserError(e, tt).replace(/([^.!?…])$/, '$1.');
        showToast(`${tt.toasts.syncFailed} ${detail} ${tt.toasts.syncFailedHint}`, 'error');
      }
      return null;
    }
  }, [showToast, syncSetup]);

  return {
    state,
    setState,
    bootError,
    usageLoading,
    setUsageLoading,
    setupStatus,
    setupChecking,
    syncSetup,
    syncState,
    language,
    t,
    shaSyncedRef,
    mutationEpochRef,
    desiredConfigRef,
    configSaveChainRef,
    configSavesInFlightRef,
  };
}

export type DashboardData = ReturnType<typeof useDashboardData>;
