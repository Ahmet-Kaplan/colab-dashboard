import { useEffect, useState } from 'react';
import type { MachineInfo } from '../types/api';
import { listMachines, probeMachineLoad, subscribeToBackendEvents } from '../api/tauri';

const POLL_MS = 10_000;
// One read-only HTTP sample per machine (no kernel is created), at most this often.
const PROBE_MS = 60_000;

function sameAccount(machine: MachineInfo, accountId: string | null): boolean {
  return (machine.account_id ?? null) === (accountId ?? null);
}

/**
 * Every running machine on the active account, for the dashboard's "deploy to a running
 * machine" picker. Reads the backend's cached multi-account list (no `colab` call of its own),
 * filters it to the active account and follows `machines-updated` pushes; `refreshKey` forces
 * a re-read, e.g. when a service changes state.
 */
export function useMachinesList(
  enabled: boolean,
  refreshKey: string,
  activeAccountId: string | null
): MachineInfo[] {
  const [machines, setMachines] = useState<MachineInfo[]>([]);

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    let lastProbeAt = 0;
    const read = () => {
      listMachines(false)
        .then((snap) => {
          if (cancelled) return;
          const own = snap.machines.filter((m) => sameAccount(m, activeAccountId));
          setMachines(own);
          // A machine is only offered as free when its VRAM use is known: sample the ones no
          // service owns.
          const unsampled = own.some((m) => m.service == null && m.endpoint && !m.load);
          if (unsampled && Date.now() - lastProbeAt >= PROBE_MS) {
            lastProbeAt = Date.now();
            probeMachineLoad()
              .then((probed) => {
                if (!cancelled) {
                  setMachines(
                    probed.machines.filter((m) => sameAccount(m, activeAccountId))
                  );
                }
              })
              .catch(() => {
                /* the backend samples again before deploying */
              });
          }
        })
        .catch(() => {
          /* the picker is optional; the Machines page reports list errors */
        });
    };
    read();
    const id = setInterval(read, POLL_MS);
    let dispose: (() => void) | undefined;
    void subscribeToBackendEvents({
      onMachinesUpdated: (next) => {
        if (!cancelled) {
          setMachines(next.filter((m) => sameAccount(m, activeAccountId)));
        }
      },
    }).then((fn) => {
      if (cancelled) fn();
      else dispose = fn;
    });
    return () => {
      cancelled = true;
      clearInterval(id);
      dispose?.();
    };
  }, [enabled, refreshKey, activeAccountId]);

  return machines;
}
