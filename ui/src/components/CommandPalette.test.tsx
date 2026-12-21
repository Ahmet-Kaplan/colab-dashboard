import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { translations } from '../i18n/translations';
import { CommandPalette } from './CommandPalette';

const pages = [
  { id: 'dashboard' as const, label: 'Dashboard' },
  { id: 'jobs' as const, label: 'Jobs' },
  { id: 'machines' as const, label: 'Machines & Credits' },
];

describe('CommandPalette (MON-6)', () => {
  it('filters entries and navigates with Enter', async () => {
    const user = userEvent.setup();
    const onNavigate = vi.fn();
    const onClose = vi.fn();
    render(
      <CommandPalette open t={translations.en} pages={pages} onNavigate={onNavigate} onClose={onClose} />
    );
    const input = screen.getByRole('textbox');
    await user.type(input, 'jobs');
    expect(screen.getByRole('option', { name: /Jobs/ })).toBeTruthy();
    await user.keyboard('{Enter}');
    expect(onNavigate).toHaveBeenCalledWith('jobs');
    expect(onClose).toHaveBeenCalled();
  });

  it('closes on Escape and shows pages when opened', async () => {
    const user = userEvent.setup();
    const onClose = vi.fn();
    render(
      <CommandPalette open t={translations.en} pages={pages} onNavigate={vi.fn()} onClose={onClose} />
    );
    expect(screen.getByText('Pages')).toBeTruthy();
    expect(screen.getByRole('option', { name: /Dashboard/ })).toBeTruthy();
    await user.keyboard('{Escape}');
    expect(onClose).toHaveBeenCalled();
  });
});
