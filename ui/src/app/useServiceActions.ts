import { useState } from 'react';
import type { AppConfig, ServiceConfig, ServiceId } from '../types/api';
import { errorCodeOf } from '../api/backendError';
import { formatUserError } from '../i18n/errorMessages';
import {
  killAllVms,
  startService,
  startServiceOnMachine,
  stopService,
  stopServices,
  updateConfig,
} from '../api/tauri';
import { normalizeDashboardState } from './dashboardState';
import type { DashboardData } from './useDashboardData';
import type { ShowToast } from './useToast';

/** Service start/stop and per-service config edits (optimistic, saved serially). */
export function useServiceActions(
  dashboard: DashboardData,
  showToast: ShowToast,
  syncLogs: () => Promise<void>,
  isDashboardVisible = () => false
) {
  const {
    state,
    setState,
    t,
    syncState,
    mutationEpochRef,
    desiredConfigRef,
    configSaveChainRef,
    configSavesInFlightRef,
  } = dashboard;
  const [busyService, setBusyService] = useState<Record<ServiceId, boolean>>({
    qwen_vl: false,
    flux: false,
    tts_tr: false,
    blender: false,
  });
  const [stoppingService, setStoppingService] = useState<Record<ServiceId, boolean>>({
    qwen_vl: false,
    flux: false,
    tts_tr: false,
    blender: false,
  });

  const handleServiceConfigPatch = async (
    serviceId: ServiceId,
    patch: Partial<ServiceConfig>
  ) => {
    if (!state) return;
    const base = desiredConfigRef.current ?? state.config;
    const nextConfig: AppConfig = {
      ...base,
      services: {
        ...base.services,
        [serviceId]: {
          ...base.services[serviceId],
          ...patch,
        },
      },
    };
    desiredConfigRef.current = nextConfig;
    configSavesInFlightRef.current += 1;
    mutationEpochRef.current += 1;
    setState((prev) => (prev ? { ...prev, config: nextConfig } : prev));

    // Send only this edit: the backend merges it into its latest config, so the save cannot
    // overwrite fields (custom models, tour progress) changed elsewhere since the UI loaded.
    const run = configSaveChainRef.current.then(() =>
      updateConfig({ services: { [serviceId]: patch } })
    );
    configSaveChainRef.current = run.catch(() => undefined);
    let failed = false;
    try {
      const saved = await run;
      mutationEpochRef.current += 1;
      if (configSavesInFlightRef.current === 1) {
        setState((prev) => (prev ? { ...prev, config: saved } : prev));
      }
    } catch (e) {
      failed = true;
      showToast(formatUserError(e, t), 'error');
    } finally {
      configSavesInFlightRef.current -= 1;
      if (configSavesInFlightRef.current === 0) {
        desiredConfigRef.current = null;
        // Roll the optimistic edit back to whatever the backend actually holds.
        if (failed) void syncState();
      }
    }
  };

  const reportStartFailure = async (serviceId: ServiceId, err: unknown) => {
    const refreshed = await syncState();
    void syncLogs();
    if (isDashboardVisible()) {
      const rt = refreshed?.services[serviceId];
      const hasInlineError = Boolean(rt?.error_message?.trim());
      if (hasInlineError) {
        const errCode = errorCodeOf(err);
        const rtCode = rt?.error_code ?? null;
        const matchesInline =
          !errCode || errCode === 'UNKNOWN' || !rtCode || rtCode === errCode;
        if (matchesInline) return;
      }
    }
    showToast(formatUserError(err, t), 'error');
  };

  const handleStartService = async (serviceId: ServiceId) => {
    mutationEpochRef.current += 1;
    setBusyService((b) => ({ ...b, [serviceId]: true }));
    try {
      const next = await startService(serviceId);
      mutationEpochRef.current += 1;
      setState(normalizeDashboardState(next));
      void syncLogs();
    } catch (e) {
      await reportStartFailure(serviceId, e);
    } finally {
      setBusyService((b) => ({ ...b, [serviceId]: false }));
    }
  };

  // Deploys to a machine that is already running, so there is no wait for a new VM.
  const handleStartServiceOnMachine = async (serviceId: ServiceId, machineId: string) => {
    mutationEpochRef.current += 1;
    setBusyService((b) => ({ ...b, [serviceId]: true }));
    try {
      const next = await startServiceOnMachine(serviceId, machineId);
      mutationEpochRef.current += 1;
      setState(normalizeDashboardState(next));
      void syncLogs();
    } catch (e) {
      await reportStartFailure(serviceId, e);
    } finally {
      setBusyService((b) => ({ ...b, [serviceId]: false }));
    }
  };

  const handleStopService = async (serviceId: ServiceId) => {
    mutationEpochRef.current += 1;
    setStoppingService((b) => ({ ...b, [serviceId]: true }));
    setBusyService((b) => ({ ...b, [serviceId]: true }));
    try {
      const next = await stopService(serviceId);
      mutationEpochRef.current += 1;
      setState(normalizeDashboardState(next));
      void syncLogs();
    } catch (e) {
      showToast(formatUserError(e, t), 'error');
    } finally {
      setStoppingService((b) => ({ ...b, [serviceId]: false }));
      setBusyService((b) => ({ ...b, [serviceId]: false }));
    }
  };

  const handleStopSelectedVms = async (ids: ServiceId[], stopAll: boolean) => {
    if (ids.length === 0 && !stopAll) return;
    mutationEpochRef.current += 1;
    try {
      const next = stopAll
        ? await killAllVms()
        : ids.length === 1
        ? await stopService(ids[0])
        : await stopServices(ids);
      mutationEpochRef.current += 1;
      setState(normalizeDashboardState(next));
      void syncLogs();
      showToast(
        stopAll
          ? t.toasts.allVmsStopped
          : t.toasts.vmsStoppedCount.replace('{count}', String(ids.length))
      );
    } catch (e) {
      showToast(formatUserError(e, t), 'error');
    }
  };

  return {
    busyService,
    stoppingService,
    handleServiceConfigPatch,
    handleStartService,
    handleStartServiceOnMachine,
    handleStopService,
    handleStopSelectedVms,
  };
}
