import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { translations } from '../i18n/translations';
import { AttentionPanel } from './AttentionPanel';

describe('AttentionPanel (MON-4, MON-9)', () => {
  it('lists critical items first and offers the copyable command', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText },
      configurable: true,
    });

    const onOpenJobs = vi.fn();
    render(<AttentionPanel t={translations.en} onOpenJobs={onOpenJobs} onOpenMachines={vi.fn()} />);

    const panel = await screen.findByTestId('attention-panel');
    await screen.findByTestId('attention-runway');
    const items = Array.from(panel.querySelectorAll('.attention-item'));
    expect(items[0].className).toContain('attention-critical');
    expect(panel.textContent).toContain('Compute units run out');

    const copyButton = screen.getByRole('button', {
      name: 'Copy command: tail -n 50 ~/colab-runs/data-prep.log',
    });
    await user.click(copyButton);
    expect(writeText).toHaveBeenCalledWith('tail -n 50 ~/colab-runs/data-prep.log');
    await waitFor(() => expect(screen.getByTestId('attention-stalled')).toBeTruthy());

    const jobsButtons = screen.getAllByRole('button', { name: 'Jobs' });
    await user.click(jobsButtons[0]);
    expect(onOpenJobs).toHaveBeenCalled();
  });
});
