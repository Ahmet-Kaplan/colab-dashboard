import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { TrayDetailView } from './TrayDetailView';
import { resetMockMachines } from '../api/tauri';
import * as api from '../api/tauri';
import { translations } from '../i18n/translations';

describe('TrayDetailView', () => {
  beforeEach(() => resetMockMachines());

  it('displays active machine count and live resource usage meters', async () => {
    render(<TrayDetailView />);

    expect(await screen.findByTestId('tray-detail-view')).toBeInTheDocument();
    await waitFor(
      () => {
        expect(screen.getByTestId('tray-detail-count').textContent).toContain('2');
      },
      { timeout: 3000 }
    );
    // The second mock account's CLI machine is not part of the active account's tray.
    expect(screen.queryByText('ball2')).not.toBeInTheDocument();

    // Probed resource usage metrics (VRAM / RAM / GPU) should appear
    await waitFor(
      () => {
        expect(screen.getAllByText(/GB/).length).toBeGreaterThan(0);
      },
      { timeout: 3000 }
    );
  });
});

describe('TrayDetailView copy', () => {
  beforeEach(() => resetMockMachines());

  it('takes its header and balance labels from the translation tables', async () => {
    render(<TrayDetailView />);
    const tr = translations.tr.tray;
    expect(await screen.findByText(tr.title)).toBeInTheDocument();
    expect(screen.getByText(tr.balance)).toBeInTheDocument();
    expect(screen.getByText(tr.burnRate)).toBeInTheDocument();
    expect(screen.getByText(tr.openApp)).toBeInTheDocument();
  });

  it('exposes the title as a heading and keeps <html lang> in sync with the tray language', async () => {
    document.documentElement.lang = 'en';
    render(<TrayDetailView />);
    expect(
      await screen.findByRole('heading', { level: 1, name: translations.tr.tray.title })
    ).toBeInTheDocument();
    await waitFor(() => expect(document.documentElement.lang).toBe('tr'));
  });
});

describe('TrayDetailView stop actions', () => {
  beforeEach(() => resetMockMachines());
  afterEach(() => vi.restoreAllMocks());

  it('keeps every in-flight stop locked and reports stop failures', async () => {
    const pending = new Map<string, { resolve: () => void; reject: (e: unknown) => void }>();
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    const stopSpy = vi.spyOn(api, 'stopMachine').mockImplementation(
      (id) =>
        new Promise((resolve, reject) => {
          pending.set(id, {
            resolve: () => resolve(undefined as never),
            reject,
          });
        })
    );
    const user = userEvent.setup();
    render(<TrayDetailView />);
    // Tray language follows the (mock) dashboard config.
    const confirmYes = new RegExp(`^(${translations.tr.machines.confirmYes}|${translations.en.machines.confirmYes})$`);
    const stopName = new RegExp(`^(${translations.tr.services.stop}|${translations.en.services.stop})$`);
    await waitFor(() => expect(screen.getAllByRole('button', { name: stopName }).length).toBe(2));
    const [first, second] = screen.getAllByRole('button', { name: stopName });

    const confirmStop = async (btn: HTMLElement) => {
      await user.click(btn);
      const group = btn.closest('article')!.querySelector('[data-testid="tray-stop-confirm"]') as HTMLElement;
      await user.click(within(group).getByRole('button', { name: confirmYes }));
    };
    await confirmStop(first);
    await confirmStop(second);
    // Starting a second stop must not unlock the first (no duplicate stop requests).
    expect(first).toBeDisabled();
    expect(second).toBeDisabled();
    await user.click(first);
    expect(screen.queryByTestId('tray-stop-confirm')).not.toBeInTheDocument();
    expect(stopSpy).toHaveBeenCalledTimes(2);

    const [firstId, secondId] = [...pending.keys()];
    await act(async () => {
      pending.get(firstId)!.reject(new Error('Unassign failed: runtime busy'));
    });
    expect(await screen.findByRole('alert')).toHaveTextContent(translations.tr.errors.stopFailed);
    expect(second).toBeDisabled();
    await act(async () => {
      pending.get(secondId)!.resolve();
    });
  });

  it('asks for inline confirmation before stopping and never stops on cancel/Escape', async () => {
    vi.spyOn(api, 'probeMachineLoad').mockImplementation(() => new Promise(() => {}));
    const stopSpy = vi.spyOn(api, 'stopMachine').mockResolvedValue(undefined as never);
    const user = userEvent.setup();
    render(<TrayDetailView />);
    const stopName = new RegExp(`^(${translations.tr.services.stop}|${translations.en.services.stop})$`);
    await waitFor(() => expect(screen.getAllByRole('button', { name: stopName }).length).toBe(2));
    const [first] = screen.getAllByRole('button', { name: stopName });

    await user.click(first);
    const group = await screen.findByTestId('tray-stop-confirm');
    expect(stopSpy).not.toHaveBeenCalled();
    // Confirm button is focused so Enter confirms without reaching for the mouse.
    const yes = within(group).getByRole('button', { name: /Yes, stop it|Evet, durdur/ });
    expect(yes).toHaveFocus();

    await user.keyboard('{Escape}');
    expect(screen.queryByTestId('tray-stop-confirm')).not.toBeInTheDocument();
    expect(first).toHaveFocus();
    expect(stopSpy).not.toHaveBeenCalled();

    await user.click(first);
    await user.click(within(await screen.findByTestId('tray-stop-confirm')).getByRole('button', { name: /Cancel|Vazgeç/ }));
    expect(first).toHaveFocus();
    expect(stopSpy).not.toHaveBeenCalled();

    await user.click(first);
    // Enter must land on the focused confirm button, so wait for the focus move first:
    // on a slow runner the keypress otherwise reached the Stop button before it.
    const confirmGroup = await screen.findByTestId('tray-stop-confirm');
    await waitFor(() =>
      expect(within(confirmGroup).getByRole('button', { name: /Yes, stop it|Evet, durdur/ })).toHaveFocus(),
    );
    await user.keyboard('{Enter}');
    await waitFor(() => expect(stopSpy).toHaveBeenCalledTimes(1));
  });
});
