import React, { Suspense, useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, CheckCircle2, RefreshCw, X } from 'lucide-react';
import {
  SERVICE_IDS,
  type AppConfig,
  type InferenceServiceId,
  type ModelEntry,
  type ServiceId,
  type TourSectionId,
  type UpdateCheckResult,
} from './types/api';
import { modelSelectionPatch, parseEligibleGpus } from './lib/gpu';
import { useMachinesList } from './app/useMachinesList';
import { formatUserError } from './i18n/errorMessages';
import {
  approveFallbackGpu,
  completeTourSection,
  confirmTrayQuit,
  dismissOnboarding,
  getCachedUpdateStatus,
  isTauriEnv,
  resetTutorials,
  type TrayConfirmRequest,
} from './api/tauri';
import { TopBar } from './components/TopBar';
import { QuickLaunchBar } from './components/QuickLaunchBar';
import { DriveAuthBanner } from './components/DriveAuthBanner';
import { OnboardingSetupCard } from './components/OnboardingSetupCard';
import { ServiceCard } from './components/ServiceCard';
import type { SettingsRequest } from './components/SettingsPage';
import { ActiveVmsPanel } from './components/ActiveVmsPanel';
import type { LogFilter } from './components/ConsolePanel';
import { SnippetsDrawer } from './components/SnippetsDrawer';
import {
  ChatPlayground,
  DriveCachePage,
  FilesPage,
  FluxPlayground,
  JobsPage,
  MachinesPage,
  ModelsPage,
  RouterPage,
  TtsPlayground,
  VideoPage,
} from './app/lazyViews';
import { AttentionPanel } from './components/AttentionPanel';
import { CommandPalette } from './components/CommandPalette';
import {
  DashboardConsole,
  LiveLogsPage,
  LiveMcpPage,
  LiveSettingsPage,
} from './app/LiveFeedViews';
import { appendLogEntry, upsertMcpRecord } from './app/liveFeeds';
import {
  applyDriveState,
  applyUsageUpdate,
  driveConnectionOf,
  resolveAccountsUpdateState,
} from './app/dashboardState';
import { Sidebar, type ViewId } from './app/Sidebar';
import { viewForInferenceService, viewForService } from './app/serviceViews';
import { ViewErrorBoundary, ViewLoading } from './app/ViewStatus';
import { useAccountActions } from './app/useAccountActions';
import { useBackendEvents } from './app/useBackendEvents';
import { useConfigActions } from './app/useConfigActions';
import { useDashboardData } from './app/useDashboardData';
import { useLiveFeeds } from './app/useLiveFeeds';
import { useServiceActions } from './app/useServiceActions';
import { useToast } from './app/useToast';
import { useToastAvoidance } from './app/toastPlacement';
import { SpotlightTour } from './tour/SpotlightTour';
import { TUTORIAL_SHA } from './tour/tutorialSha';
import { TOUR_SECTION_ORDER } from './tour/tourSteps';
import {
  remainingTourSections,
  shouldAutoStartTour,
  tourExitEffects,
  type TourExit,
} from './tour/guidance';

export { TOAST_DURATION_MS } from './app/useToast';

export const App: React.FC = () => {
  const [view, setView] = useState<ViewId>('dashboard');
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [sidebarHidden, setSidebarHidden] = useState(() => {
    try {
      return window.localStorage.getItem('colab-dashboard.sidebar-hidden') === '1';
    } catch {
      return false;
    }
  });
  const [speechLanguage, setSpeechLanguage] = useState<string>();
  const viewRef = useRef<ViewId>(view);
  viewRef.current = view;
  const [settingsRequest, setSettingsRequest] = useState<SettingsRequest | null>(null);
  const openSettings = (section: SettingsRequest['section'], focusToken = false) => {
    setSettingsRequest({ section, focusToken });
    setView('settings');
  };
  const navigate = (next: ViewId) => {
    if (next === 'settings') setSettingsRequest(null);
    setView(next);
  };
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const mod = e.metaKey || e.ctrlKey;
      const key = e.key.toLowerCase();
      if (mod && key === 'k') {
        e.preventDefault();
        setPaletteOpen((prev) => !prev);
        return;
      }
      if (mod && key === 'b') {
        e.preventDefault();
        setSidebarHidden((prev) => {
          const next = !prev;
          try {
            window.localStorage.setItem('colab-dashboard.sidebar-hidden', next ? '1' : '0');
          } catch {
            /* storage may be unavailable; the toggle still works for this session */
          }
          return next;
        });
        return;
      }
      if (e.key === 'Escape') {
        setPaletteOpen(false);
        return;
      }
      if (e.key === '/' && !mod) {
        const target = e.target as HTMLElement | null;
        const tag = target?.tagName?.toLowerCase();
        const typing =
          tag === 'input' || tag === 'textarea' || target?.isContentEditable === true;
        if (typing) return;
        const search = document.querySelector<HTMLInputElement>('[data-search-input]');
        if (search) {
          e.preventDefault();
          search.focus();
        }
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const { toast, showToast, dismissToast } = useToast();
  const toastRegionRef = useRef<HTMLDivElement>(null);
  useToastAvoidance(toastRegionRef, toast);
  const dashboard = useDashboardData(showToast);
  const {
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
  } = dashboard;
  // Live logs, MCP activity and update progress live in stores outside App state so their
  // high-frequency events only re-render the views that show them.
  const { feeds, syncLogs, syncMcp, clearLogs: handleClearLogs } = useLiveFeeds();
  const {
    busyService,
    stoppingService,
    handleServiceConfigPatch,
    handleStartService,
    handleStartServiceOnMachine,
    handleStopService,
    handleStopSelectedVms,
  } = useServiceActions(dashboard, showToast, syncLogs, () => viewRef.current === 'dashboard');
  const {
    handleRefreshUsage,
    handleSwitchAccount,
    handleSwitchAccountWithStop,
    handleRemoveAccount,
    handleCancelAddAccount,
    handleStartAddAccount,
    handleCompleteAddAccount,
    handleImportCliAccount,
    handleRefreshAllAccountsUsage,
  } = useAccountActions(dashboard, showToast);
  const {
    handleSaveConfig,
    handleConnectDrive,
    handleConfirmDriveAuth,
    handleToggleFastMode,
    handleSetupPersistentDriveFromBar,
    handleAddCustomModel,
    handleRemoveCustomModel,
  } = useConfigActions(dashboard, showToast);

  const [consoleFilter, setConsoleFilter] = useState<LogFilter>('all');
  const [snippetsOpen, setSnippetsOpen] = useState(false);
  const [activeTour, setActiveTour] = useState<TourSectionId | null>(null);
  const [pendingPrompts, setPendingPrompts] = useState<
    Partial<Record<InferenceServiceId, { text: string; token: number } | null>>
  >({});
  const quickLaunchTokenRef = useRef(0);
  const [onboardingLocalDismissed, setOnboardingLocalDismissed] = useState(false);
  const [onboardingForcedOpen, setOnboardingForcedOpen] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const [pendingTrayConfirm, setPendingTrayConfirm] = useState<TrayConfirmRequest | null>(null);
  const promptedSectionsRef = useRef<Set<TourSectionId>>(new Set());

  // Initial load
  useEffect(() => {
    void syncState();
    void syncLogs();
    void syncMcp();
    void getCachedUpdateStatus()
      .then((cached) => {
        if (cached) setUpdateInfo(cached);
      })
      .catch(() => {});

    const loadingCap = setTimeout(() => setUsageLoading(false), 6000);
    return () => clearTimeout(loadingCap);
  }, [syncState, syncLogs, syncMcp, setUsageLoading]);

  // Boot screen: after a while without settings, say that it is slow rather than spin silently.
  const [bootSlow, setBootSlow] = useState(false);
  const booted = state != null;
  useEffect(() => {
    if (booted) return;
    const id = setTimeout(() => setBootSlow(true), 8000);
    return () => clearTimeout(id);
  }, [booted]);

  // Tauri live event subscriptions
  useBackendEvents({
    onNavigateTab: (tab) => {
      if (tab === 'drive_cache') {
        navigate('driveCache');
        return;
      }
      if (
        tab === 'dashboard' ||
        tab === 'chat' ||
        tab === 'flux' ||
        tab === 'tts' ||
        tab === 'machines' ||
        tab === 'models' ||
        tab === 'driveCache' ||
        tab === 'router' ||
        tab === 'mcp' ||
        tab === 'logs' ||
        tab === 'jobs' ||
        tab === 'settings'
      ) {
        navigate(tab);
      }
    },
    onServiceStateChanged: (runtime) => {
      setState((prev) =>
        prev
          ? {
              ...prev,
              services: {
                ...prev.services,
                [runtime.service]: runtime,
              },
            }
          : prev
      );
    },
    onUsageUpdated: (usage) => {
      setUsageLoading(false);
      setState((prev) => (prev ? applyUsageUpdate(prev, usage) : prev));
    },
    onDriveStateChanged: (drive) => {
      setState((prev) => (prev ? applyDriveState(prev, drive) : prev));
    },
    onAccountsUpdated: (accounts) => {
      setState((prev) => {
        if (!prev) return prev;
        return {
          ...prev,
          ...resolveAccountsUpdateState(prev, accounts),
        };
      });
    },
    onLogAppended: (entry) => {
      feeds.logs.set((prev) => appendLogEntry(prev, entry));
    },
    onMcpActivityUpdated: (record) => {
      feeds.mcpRecords.set((prev) => upsertMcpRecord(prev, record));
    },
    onUpdateAvailable: (info) => {
      setUpdateInfo(info);
    },
    onUpdateProgress: (progress) => {
      feeds.updateProgress.set(progress);
    },
    onTrayConfirmAction: (request) => {
      if (!request || (request.action !== 'kill_all' && request.action !== 'quit')) return;
      setPendingTrayConfirm((prev) => prev ?? request);
    },
  });

  // Lightweight fallback polling
  useEffect(() => {
    const intervalMs = isTauriEnv() ? 5000 : 1200;
    const id = setInterval(() => {
      void syncState();
      if (!isTauriEnv()) void syncLogs();
    }, intervalMs);
    return () => clearInterval(id);
  }, [syncState, syncLogs]);

  // First-run setup checklist visibility. Computed before the early return so the tour gate
  // below can see it: the dashboard tour waits until the checklist is resolved or dismissed.
  const needsCli = setupStatus !== null && !setupStatus.cli_found;
  const needsAuth =
    setupStatus !== null && !setupStatus.authenticated && (state?.accounts?.length ?? 0) === 0;
  const needsDrive = state != null && !state.config.use_drive_cache;
  const showOnboarding =
    state != null &&
    (onboardingForcedOpen ||
      (!state.config.onboarding_dismissed &&
        !onboardingLocalDismissed &&
        (needsCli || needsAuth || needsDrive)));
  // While the first-run CLI/auth probe runs we don't yet know whether the checklist will appear;
  // hold the dashboard tour so it can't open first and end up covering the checklist.
  const setupGateActive =
    showOnboarding || (state != null && !state.config.onboarding_dismissed && setupChecking);

  // First-visit per-section spotlight tour trigger. Keyed on derived values only: depending on
  // the whole `state` made every poll/live event cancel the pending timer, losing the tour.
  const stateLoaded = state != null;
  const completedToursKey = (state?.config.completed_tour_sections ?? []).join(',');
  const tourOpen = activeTour != null;
  useEffect(() => {
    // A direct shortcut needs its own panel, while the settings tour starts on General.
    if (view === 'settings' && settingsRequest) return;
    const completed = completedToursKey ? completedToursKey.split(',') : [];
    const decide = () =>
      shouldAutoStartTour({
        view,
        ready: stateLoaded && shaSyncedRef.current,
        completed,
        prompted: promptedSectionsRef.current,
        setupCardVisible: setupGateActive,
        tourOpen,
      });
    if (!decide()) return;
    const timer = setTimeout(() => {
      if (!decide()) return;
      promptedSectionsRef.current.add(view as TourSectionId);
      setActiveTour(view as TourSectionId);
    }, 280);
    return () => clearTimeout(timer);
  }, [view, stateLoaded, completedToursKey, setupGateActive, tourOpen, shaSyncedRef, settingsRequest]);

  const completedSections = state?.config.completed_tour_sections ?? [];

  const modelsByService = useMemo(() => {
    const map: Record<ServiceId, ModelEntry[]> = {
      qwen_vl: [],
      flux: [],
      tts_tr: [],
      blender: [],
    };
    if (!state) return map;
    for (const m of state.catalog) {
      if (map[m.service]) map[m.service].push(m);
    }
    return map;
  }, [state]);

  // A model picked in a playground becomes the service's selected model, so it is still
  // selected after a restart. While the VM is up only the id is saved: its GPU is fixed.
  const rememberModel = (sid: ServiceId, modelId: string, saved?: ModelEntry) => {
    if (!state) return;
    const cfg = state.config.services[sid];
    if (!cfg || cfg.selected_model_id === modelId) return;
    // A wizard save and selection share one render. Its catalog predates the new entry.
    const model = saved ?? state.catalog.find((m) => m.id === modelId && m.service === sid);
    if (!model) return;
    const status = state.services[sid]?.status;
    const vmUp = status === 'running' || status === 'starting' || status === 'stopping';
    void handleServiceConfigPatch(
      sid,
      vmUp
        ? { selected_model_id: modelId }
        : modelSelectionPatch(cfg, model, parseEligibleGpus(state.usage.raw_output))
    );
  };

  // Running machines a card can deploy to; re-read whenever a service changes state.
  const serviceStatusKey = state
    ? SERVICE_IDS.map((sid) => state.services[sid]?.status ?? '').join('|')
    : '';
  const machines = useMachinesList(
    stateLoaded && view === 'dashboard',
    serviceStatusKey,
    state?.active_account_id ?? null
  );

  const activeVmCount = useMemo(() => {
    if (!state) return 0;
    return Object.values(state.services).filter(
      (s) => s.status === 'running' || s.status === 'starting'
    ).length;
  }, [state]);

  const handleEnableDriveFromOnboarding = async (cachePath: string): Promise<void> => {
    if (!state) return;
    await handleSaveConfig({
      ...state.config,
      use_drive_cache: true,
      drive_cache_path: cachePath,
      onboarding_dismissed: true,
    });
    setOnboardingLocalDismissed(true);
    setOnboardingForcedOpen(false);
  };

  const handleDismissOnboarding = async (): Promise<void> => {
    setOnboardingLocalDismissed(true);
    setOnboardingForcedOpen(false);
    if (!state) return;
    mutationEpochRef.current += 1;
    try {
      const updated = await dismissOnboarding(true);
      mutationEpochRef.current += 1;
      if (updated && typeof updated === 'object' && 'onboarding_dismissed' in updated) {
        setState((prev) => (prev ? { ...prev, config: updated } : prev));
      } else {
        setState((prev) =>
          prev
            ? { ...prev, config: { ...prev.config, onboarding_dismissed: true } }
            : prev
        );
      }
    } catch {
      try {
        await handleSaveConfig({ ...state.config, onboarding_dismissed: true });
      } catch {
        // local state already dismissed cleanly
      }
    }
  };

  const handleOpenOnboarding = () => {
    setOnboardingForcedOpen(true);
    setOnboardingLocalDismissed(false);
    setView('dashboard');
    void syncSetup();
  };

  const handleQuickLaunchSubmit = (service: InferenceServiceId, promptText: string): void => {
    const token = ++quickLaunchTokenRef.current;
    setPendingPrompts((prev) => ({
      ...prev,
      [service]: { text: promptText, token },
    }));
    if (
      state &&
      !state.config.auto_wake &&
      state.services[service]?.status === 'sleeping'
    ) {
      void handleStartService(service);
    }
    setView(viewForInferenceService(service));
  };

  // Offered by the setup card once the required steps are done: the auto-start waits for the card
  // to go away, which never happens for a user who leaves it open.
  const handleStartDashboardTourFromSetup = () => {
    promptedSectionsRef.current.add('dashboard');
    setActiveTour('dashboard');
  };

  const handleStartTourSection = (section: TourSectionId) => {
    if (section === 'settings') openSettings('general');
    else setView(section);
    setTimeout(() => {
      setActiveTour(section);
    }, 120);
  };

  // Persist tour completion (finished, skipped or "skip all") optimistically, then confirm with
  // the backend. Every exit is remembered so a tour never auto-opens twice.
  const persistCompletedSections = async (sections: TourSectionId[]) => {
    if (sections.length === 0) return;
    mutationEpochRef.current += 1;
    setState((prev) => {
      if (!prev) return prev;
      const cur = prev.config.completed_tour_sections ?? [];
      const merged = [...cur, ...sections.filter((s) => !cur.includes(s))];
      return { ...prev, config: { ...prev.config, completed_tour_sections: merged } };
    });
    try {
      let updated: AppConfig | null = null;
      for (const section of sections) {
        updated = await completeTourSection(section, TUTORIAL_SHA);
      }
      mutationEpochRef.current += 1;
      if (updated) {
        const cfg = updated;
        setState((prev) => (prev ? { ...prev, config: cfg } : prev));
      }
    } catch (e) {
      mutationEpochRef.current += 1;
      showToast(formatUserError(e, t), 'error');
    }
  };

  const handleTourExit = (section: TourSectionId, exit: TourExit) => {
    setActiveTour(null);
    const { complete, feedback } = tourExitEffects(
      exit,
      section,
      state?.config.completed_tour_sections ?? []
    );
    if (exit === 'skippedAll') {
      for (const s of TOUR_SECTION_ORDER) promptedSectionsRef.current.add(s);
    }
    void persistCompletedSections(complete);
    if (feedback === 'skipped') showToast(t.tour.skippedToast);
    if (feedback === 'skippedAll') showToast(t.tour.skippedAllToast);
  };

  const handleSkipAllTips = () => {
    setActiveTour(null);
    for (const s of TOUR_SECTION_ORDER) promptedSectionsRef.current.add(s);
    void persistCompletedSections(remainingTourSections(state?.config.completed_tour_sections ?? []));
    showToast(t.tour.skippedAllToast);
  };

  const handleResetAllTours = async () => {
    try {
      const updated = await resetTutorials(TUTORIAL_SHA);
      promptedSectionsRef.current.clear();
      setState((prev) => (prev ? { ...prev, config: updated } : prev));
      setView('dashboard');
      setTimeout(() => {
        promptedSectionsRef.current.add('dashboard');
        setActiveTour('dashboard');
      }, 160);
    } catch (e) {
      showToast(formatUserError(e, t), 'error');
    }
  };

  if (!state) {
    return (
      <div className="app-boot">
        <img className="app-boot-logo" src="/app-icon.png" alt="" />
        {bootError != null ? (
          <div className="app-boot-error" role="alert">
            <strong className="app-boot-error-title">
              <AlertTriangle size={15} aria-hidden="true" />
              {t.boot.failedTitle}
            </strong>
            <span className="app-boot-error-detail">{formatUserError(bootError, t)}</span>
            <span className="app-boot-hint">{t.boot.failedHint}</span>
            <button type="button" className="btn btn-sm" onClick={() => void syncState()}>
              <RefreshCw size={13} aria-hidden="true" />
              {t.boot.retry}
            </button>
          </div>
        ) : (
          <div className="app-boot-status" role="status" aria-live="polite">
            <span className="app-boot-label">{t.common.loading}</span>
            <span className="app-boot-hint">{bootSlow ? t.boot.slow : t.boot.hint}</span>
          </div>
        )}
        <span className="app-boot-track" aria-hidden="true" />
      </div>
    );
  }

  const driveState = driveConnectionOf(state);
  const accounts = state.accounts ?? [];
  const activeAccountId = state.active_account_id ?? null;

  return (
    <div className={`app-shell ${sidebarHidden ? 'sidebar-hidden' : ''}`}>
      <Sidebar
        view={view}
        services={state.services}
        activeAssignments={state.usage.active_assignments}
        mcpRecords={feeds.mcpRecords}
        t={t}
        onNavigate={navigate}
        onOpenSnippets={() => setSnippetsOpen(true)}
      />

      <div className="main-column">
        <TopBar
          usage={state.usage}
          usageLoading={usageLoading}
          activeVms={activeVmCount}
          services={state.services}
          apiBaseUrl={state.api_base_url}
          openaiBaseUrl={state.openai_base_url}
          anthropicBaseUrl={state.anthropic_base_url}
          completedTourSections={completedSections}
          accounts={accounts}
          activeAccountId={activeAccountId}
          updateInfo={updateInfo}
          t={t}
          onStopServices={handleStopSelectedVms}
          onRefreshUsage={handleRefreshUsage}
          onSwitchAccount={handleSwitchAccount}
          onSwitchAccountWithStop={handleSwitchAccountWithStop}
          onAddAccountShortcut={() => openSettings('accounts')}
          onRefreshAllAccountsUsage={handleRefreshAllAccountsUsage}
          onOpenAccountSettings={() => openSettings('accounts')}
          onOpenUpdateSettings={() => openSettings('updates')}
          onOpenSnippets={() => setSnippetsOpen(true)}
          onStartTourSection={handleStartTourSection}
          onResetAllTours={handleResetAllTours}
          onSkipAllTips={handleSkipAllTips}
          onOpenOnboarding={handleOpenOnboarding}
          trayConfirmRequest={pendingTrayConfirm}
          onClearTrayConfirm={() => setPendingTrayConfirm(null)}
          onConfirmTrayQuit={async () => {
            try {
              await confirmTrayQuit();
            } catch (e) {
              showToast(formatUserError(e, t), 'error');
              throw e;
            }
          }}
        />

        <DriveAuthBanner
          driveState={driveState}
          t={t}
          onConfirmDriveAuth={handleConfirmDriveAuth}
        />

        <main className="content-area">
          {view === 'dashboard' && (
            <>
              <div className="section-header">
                <h2>{t.dashboard.title}</h2>
              </div>

              <AttentionPanel
                t={t}
                refreshToken={`${activeVmCount}:${state.usage.last_updated_at ?? ''}`}
                onOpenJobs={() => navigate('jobs')}
                onOpenMachines={() => navigate('machines')}
              />

              <QuickLaunchBar
                t={t}
                fastMode={state.config.fast_gpu_fallback ?? true}
                useDriveCache={state.config.use_drive_cache}
                driveState={driveState}
                services={state.services}
                onToggleFastMode={(enabled) => void handleToggleFastMode(enabled)}
                onSetupDrive={handleSetupPersistentDriveFromBar}
                onSubmit={handleQuickLaunchSubmit}
              />

              {showOnboarding && (
                <OnboardingSetupCard
                  setupStatus={setupStatus}
                  accountsCount={accounts.length}
                  useDriveCache={state.config.use_drive_cache}
                  driveCachePath={state.config.drive_cache_path}
                  checking={setupChecking}
                  t={t}
                  onRecheckSetup={syncSetup}
                  onOpenAccountsSettings={() => openSettings('accounts')}
                  onEnableDriveCache={handleEnableDriveFromOnboarding}
                  onSkip={handleDismissOnboarding}
                  onStartTour={
                    activeTour == null && !completedSections.includes('dashboard')
                      ? handleStartDashboardTourFromSetup
                      : undefined
                  }
                />
              )}

              <ActiveVmsPanel
                services={state.services}
                catalog={state.catalog}
                busyService={busyService}
                t={t}
                onStopService={handleStopService}
              />

              <div className="services-grid" data-tour="services-grid">
                {SERVICE_IDS.filter(
                  (sid) => state.services[sid] && state.config.services[sid]
                ).map((sid) => {
                  const occupiedGpus = SERVICE_IDS
                    .filter((other) => {
                      if (other === sid) return false;
                      const st = state.services[other]?.status;
                      return st === 'running' || st === 'starting';
                    })
                    .map((other) => state.config.services[other].gpu);
                  return (
                  <ServiceCard
                    key={sid}
                    serviceId={sid}
                    config={state.config.services[sid]}
                    runtime={state.services[sid]}
                    models={modelsByService[sid]}
                    eligibleGpus={parseEligibleGpus(state.usage.raw_output)}
                    occupiedGpus={occupiedGpus}
                    machines={machines}
                    t={t}
                    busy={busyService[sid]}
                    stopping={stoppingService[sid]}
                    useDriveCache={state.config.use_drive_cache}
                    driveStatus={driveState.drive_status}
                    driveAuthUrl={driveState.drive_auth_url}
                    driveAuthAutoDetect={driveState.drive_auth_auto_detect}
                    onConfirmDriveAuth={handleConfirmDriveAuth}
                    onConfigChange={(patch) => handleServiceConfigPatch(sid, patch)}
                    onStart={() => handleStartService(sid)}
                    onStartOnMachine={(machineId) => handleStartServiceOnMachine(sid, machineId)}
                    onApproveFallbackOnce={(gpu) => approveFallbackGpu(sid, gpu)}
                    onStop={() => handleStopService(sid)}
                    onOpenHfSettings={() => openSettings('access', true)}
                    onOpenAccountSettings={() => openSettings('accounts')}
                    onOpenPlayground={() => {
                      const target = viewForService(sid);
                      if (target) setView(target);
                    }}
                  />
                  );
                })}
              </div>

              <DashboardConsole
                logs={feeds.logs}
                filter={consoleFilter}
                onFilterChange={setConsoleFilter}
                onClear={() =>
                  void handleClearLogs(consoleFilter === 'all' ? null : consoleFilter)
                }
                t={t}
              />
            </>
          )}

          <ViewErrorBoundary key={view} t={t} onBack={() => setView('dashboard')}>
          <Suspense fallback={<ViewLoading t={t} view={view} />}>
            {view === 'chat' && (
              <ChatPlayground
                apiBaseUrl={state.openai_base_url ?? state.api_base_url}
                apiKey={state.config.api_key}
                autoWake={state.config.auto_wake}
                runtime={state.services.qwen_vl}
                models={modelsByService.qwen_vl}
                selectedModelId={state.config.services.qwen_vl.selected_model_id}
                driveState={driveState}
                onConfirmDriveAuth={handleConfirmDriveAuth}
                pendingPrompt={pendingPrompts.qwen_vl ?? null}
                onPendingPromptConsumed={() =>
                  setPendingPrompts((prev) => ({ ...prev, qwen_vl: null }))
                }
                t={t}
                onStartService={() => void handleStartService('qwen_vl')}
                onSelectModel={(id) => rememberModel('qwen_vl', id)}
              />
            )}

            {view === 'flux' && (
              <FluxPlayground
                apiBaseUrl={state.openai_base_url ?? state.api_base_url}
                apiKey={state.config.api_key}
                autoWake={state.config.auto_wake}
                runtime={state.services.flux}
                models={modelsByService.flux}
                selectedModelId={state.config.services.flux.selected_model_id}
                driveState={driveState}
                onConfirmDriveAuth={handleConfirmDriveAuth}
                pendingPrompt={pendingPrompts.flux ?? null}
                onPendingPromptConsumed={() =>
                  setPendingPrompts((prev) => ({ ...prev, flux: null }))
                }
                t={t}
                onStartService={() => void handleStartService('flux')}
                onSelectModel={(id) => rememberModel('flux', id)}
              />
            )}

            {view === 'tts' && (
              <TtsPlayground
                speechLanguage={speechLanguage}
                onSpeechLanguageChange={setSpeechLanguage}
                apiBaseUrl={state.openai_base_url ?? state.api_base_url}
                apiKey={state.config.api_key}
                autoWake={state.config.auto_wake}
                runtime={state.services.tts_tr}
                models={modelsByService.tts_tr}
                selectedModelId={state.config.services.tts_tr.selected_model_id}
                driveState={driveState}
                onConfirmDriveAuth={handleConfirmDriveAuth}
                pendingPrompt={pendingPrompts.tts_tr ?? null}
                onPendingPromptConsumed={() =>
                  setPendingPrompts((prev) => ({ ...prev, tts_tr: null }))
                }
                t={t}
                onStartService={() => void handleStartService('tts_tr')}
                onSelectModel={(id) => rememberModel('tts_tr', id)}
              />
            )}

            {view === 'jobs' && <JobsPage t={t} onToast={showToast} />}

            {view === 'video' && (
              <VideoPage
                apiBaseUrl={state.openai_base_url ?? state.api_base_url}
                apiKey={state.config.api_key}
                t={t}
              />
            )}

            {view === 'files' && (
              <FilesPage config={state.config} services={state.services} t={t} />
            )}

            {view === 'machines' && (
              <MachinesPage
                t={t}
                language={language}
                onToast={showToast}
                activeAccountId={activeAccountId}
              />
            )}

            {view === 'models' && (
              <ModelsPage
                speechLanguage={speechLanguage}
                onSpeechLanguageChange={setSpeechLanguage}
                config={state.config}
                catalog={state.catalog}
                services={{
                  qwen_vl: state.services.qwen_vl,
                  flux: state.services.flux,
                  tts_tr: state.services.tts_tr,
                }}
                driveState={driveState}
                t={t}
                onAddCustomModel={handleAddCustomModel}
                onRemoveCustomModel={handleRemoveCustomModel}
                onSelectModelForService={rememberModel}
                onOpenDriveSettings={() => openSettings('access')}
                onOpenHfSettings={() => openSettings('access', true)}
              />
            )}

            {view === 'driveCache' && (
              <DriveCachePage
                key={JSON.stringify([activeAccountId, state.config.drive_cache_path, driveState?.drive_persistent_configured])}
                config={state.config}
                driveState={driveState}
                activeAccountId={activeAccountId}
                t={t}
                onOpenDriveSettings={() => openSettings('access')}
                onToast={showToast}
              />
            )}

            {view === 'router' && (
              <RouterPage
                config={state.config}
                openaiBaseUrl={
                  state.openai_base_url ??
                  `http://127.0.0.1:${state.config.api_port}/openai/v1`
                }
                anthropicBaseUrl={
                  state.anthropic_base_url ??
                  `http://127.0.0.1:${state.config.api_port}/anthropic`
                }
                compatBaseUrl={state.api_base_url}
                catalog={state.catalog}
                t={t}
                onSaveConfig={handleSaveConfig}
              />
            )}

            {view === 'mcp' && (
              <LiveMcpPage
                records={feeds.mcpRecords}
                config={state.config}
                t={t}
                onSaveConfig={handleSaveConfig}
              />
            )}

            {view === 'logs' && (
              <LiveLogsPage
                logs={feeds.logs}
                t={t}
                onClearLogs={handleClearLogs}
              />
            )}

            {view === 'settings' && (
              <LiveSettingsPage
                feeds={feeds}
                config={state.config}
                openaiBaseUrl={state.openai_base_url}
                anthropicBaseUrl={state.anthropic_base_url}
                driveState={driveState}
                accounts={accounts}
                activeAccountId={activeAccountId}
                activeVms={activeVmCount}
                t={t}
                onSaveConfig={handleSaveConfig}
                onAddCustomModel={handleAddCustomModel}
                onRemoveCustomModel={handleRemoveCustomModel}
                onOpenModelsPage={() => navigate('models')}
                onOpenDriveCachePage={() => navigate('driveCache')}
                onResetAllTours={handleResetAllTours}
                onOpenOnboarding={handleOpenOnboarding}
                onConnectDrive={handleConnectDrive}
                onConfirmDriveAuth={handleConfirmDriveAuth}
                onSwitchAccount={handleSwitchAccount}
                onSwitchAccountWithStop={handleSwitchAccountWithStop}
                onRemoveAccount={handleRemoveAccount}
                onStartAddAccount={handleStartAddAccount}
                onCompleteAddAccount={handleCompleteAddAccount}
                onCancelAddAccount={handleCancelAddAccount}
                onImportCliAccount={handleImportCliAccount}
                onRefreshAllAccountsUsage={handleRefreshAllAccountsUsage}
                updateInfo={updateInfo}
                onUpdateInfoChange={setUpdateInfo}
                request={settingsRequest}
              />
            )}
          </Suspense>
          </ViewErrorBoundary>
        </main>
      </div>

      <CommandPalette
        open={paletteOpen}
        t={t}
        pages={[
          { id: 'dashboard', label: t.nav.dashboard },
          { id: 'chat', label: t.nav.chat },
          { id: 'flux', label: t.nav.flux },
          { id: 'tts', label: t.nav.tts },
          { id: 'machines', label: t.nav.machines },
          { id: 'models', label: t.nav.models },
          { id: 'driveCache', label: t.nav.driveCache },
          { id: 'jobs', label: t.nav.jobs },
          { id: 'router', label: t.nav.router },
          { id: 'mcp', label: t.nav.mcp },
          { id: 'logs', label: t.nav.logs },
          { id: 'settings', label: t.nav.settings },
        ]}
        onNavigate={navigate}
        onClose={() => setPaletteOpen(false)}
      />

      <SnippetsDrawer
        open={snippetsOpen}
        apiBaseUrl={state.api_base_url}
        openaiBaseUrl={state.openai_base_url}
        anthropicBaseUrl={state.anthropic_base_url}
        apiKey={state.config.api_key}
        qwenModel={state.config.services.qwen_vl.selected_model_id}
        fluxModel={state.config.services.flux.selected_model_id}
        ttsModel={state.config.services.tts_tr.selected_model_id}
        t={t}
        onClose={() => setSnippetsOpen(false)}
      />

      <SpotlightTour
        activeSection={activeTour}
        completedSections={completedSections}
        language={language}
        t={t}
        onSelectSection={handleStartTourSection}
        onExit={handleTourExit}
      />

      {/* The live region stays mounted so screen readers announce each new toast reliably. */}
      <div ref={toastRegionRef} className="toast-region" role="status" aria-live="polite">
        {toast && (
          <div className={`toast toast-${toast.tone}`}>
            {toast.tone === 'error' ? (
              <AlertTriangle size={15} className="toast-icon" aria-hidden="true" />
            ) : (
              <CheckCircle2 size={15} className="toast-icon" aria-hidden="true" />
            )}
            <span className="toast-text">{toast.text}</span>
            <button
              type="button"
              className="toast-close"
              aria-label={t.toasts.dismiss}
              onClick={dismissToast}
            >
              <X size={14} aria-hidden="true" />
            </button>
          </div>
        )}
      </div>
    </div>
  );
};
