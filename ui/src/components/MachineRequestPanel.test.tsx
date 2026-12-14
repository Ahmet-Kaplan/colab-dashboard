import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { MachineRequestPanel } from './MachineRequestPanel';
import { translations } from '../i18n/translations';
import type { MachineRequestInfo } from '../types/api';

const t = translations.en;
const tr = t.machines.request;

const request = (over: Partial<MachineRequestInfo>): MachineRequestInfo => ({
  status: 'searching',
  gpu: 'A100',
  high_mem: false,
  retry_gpus: [],
  session_name: 'colabdash-machine-ab12cd',
  round: 2,
  message: 'Round 2/∞: trying A100 (40 GB VRAM)...',
  provisioned_gpu: null,
  started_at: new Date(0).toISOString(),
  finished_at: null,
  release_at: null,
  ...over,
});

describe('MachineRequestPanel', () => {
  it('requests the chosen GPU with only the fallbacks the user ticked', async () => {
    const user = userEvent.setup();
    const onRequest = vi.fn();
    render(
      <MachineRequestPanel
        request={null}
        eligibleGpus={['T4', 'L4', 'A100']}
        t={t}
        language="en"
        busy={false}
        onRequest={onRequest}
        onCancel={vi.fn()}
      />
    );
    // Ineligible GPUs are not offered at all.
    expect(screen.queryByRole('button', { name: 'H100' })).toBeNull();
    await user.click(screen.getByRole('button', { name: tr.start }));
    expect(onRequest).toHaveBeenLastCalledWith('L4', false, []);
    await user.click(screen.getByRole('button', { name: 'T4' }));
    await user.click(screen.getByRole('button', { name: tr.start }));
    expect(onRequest).toHaveBeenLastCalledWith('L4', false, ['T4']);
  });

  it('shows the running search with a cancel button', async () => {
    const user = userEvent.setup();
    const onCancel = vi.fn();
    render(
      <MachineRequestPanel
        request={request({})}
        eligibleGpus={null}
        t={t}
        language="en"
        busy={false}
        onRequest={vi.fn()}
        onCancel={onCancel}
      />
    );
    expect(screen.getByTestId('machine-request')).toHaveTextContent('Looking for a A100 machine');
    expect(screen.queryByRole('button', { name: tr.start })).toBeNull();
    await user.click(screen.getByRole('button', { name: tr.cancel }));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  it('announces the ready machine with the GPU that was actually assigned', () => {
    render(
      <MachineRequestPanel
        request={request({
          status: 'ready',
          provisioned_gpu: 'H100',
          message: null,
          release_at: new Date(Date.UTC(2026, 0, 1, 12, 30)).toISOString(),
        })}
        eligibleGpus={null}
        t={t}
        language="en"
        busy={false}
        onRequest={vi.fn()}
        onCancel={vi.fn()}
      />
    );
    expect(screen.getByTestId('machine-request')).toHaveTextContent(
      'Machine ready: H100 (colabdash-machine-ab12cd)'
    );
  });

  it('keeps the form and shows the reason after a failed request', () => {
    render(
      <MachineRequestPanel
        request={request({ status: 'failed', message: 'quota exceeded' })}
        eligibleGpus={null}
        t={t}
        language="en"
        busy={false}
        onRequest={vi.fn()}
        onCancel={vi.fn()}
      />
    );
    expect(screen.getByRole('alert')).toHaveTextContent(tr.failed);
    expect(screen.getByRole('button', { name: tr.start })).toBeEnabled();
  });
});
