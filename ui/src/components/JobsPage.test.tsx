import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { translations } from '../i18n/translations';
import { JobsPage } from './JobsPage';

describe('JobsPage (MON-1, MON-3, CDX-1)', () => {
  it('lists mock jobs, shows progress and jumps to the last error of a failed job', async () => {
    const user = userEvent.setup();
    render(<JobsPage t={translations.en} />);
    const trainRow = await screen.findByTestId('job-row-train-gpu.log');
    expect(trainRow.textContent).toContain('62%');
    expect(screen.getByTestId('job-row-eval-sweep.log').textContent).toContain('Failed');

    await user.click(screen.getByTestId('job-row-eval-sweep.log'));
    const jump = await screen.findByRole('button', { name: 'Jump to last error' });
    expect(jump).toBeTruthy();
    expect(screen.getAllByText(/ValueError: expected 4 columns, got 3/).length).toBeGreaterThan(0);
    await waitFor(() =>
      expect(document.querySelectorAll('[data-error-line="true"]').length).toBeGreaterThan(0)
    );
  });

  it('shows session history events on the sessions tab', async () => {
    const user = userEvent.setup();
    render(<JobsPage t={translations.en} />);
    await screen.findByTestId('job-row-train-gpu.log');
    await user.click(screen.getByRole('tab', { name: 'Sessions' }));
    expect(await screen.findByText('Session history')).toBeTruthy();
    expect(await screen.findByText('ValueError: expected 4 columns, got 3')).toBeTruthy();
  });

  it('shows the persistent job ledger and retries a failed service job', async () => {
    const user = userEvent.setup();
    const onToast = vi.fn();
    render(<JobsPage t={translations.en} onToast={onToast} />);
    await screen.findByTestId('job-row-train-gpu.log');
    await user.click(screen.getByRole('tab', { name: 'History' }));
    const failed = await screen.findByTestId('ledger-service_start');
    expect(failed.textContent).toContain('A100 capacity unavailable');
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await waitFor(() => expect(onToast).toHaveBeenCalledWith('Retry'));
  });
});
