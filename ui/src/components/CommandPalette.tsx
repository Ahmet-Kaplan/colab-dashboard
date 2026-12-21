import React, { useEffect, useMemo, useRef, useState } from 'react';
import { FileText, LayoutDashboard, Search, Server } from 'lucide-react';
import type { JobInfo, MachineInfo } from '../types/api';
import type { Translations } from '../i18n/translations';
import type { ViewId } from '../app/Sidebar';
import { listJobs, listMachines } from '../api/tauri';
import { useModalFocus } from '../lib/useModalFocus';

interface CommandPaletteProps {
  open: boolean;
  t: Translations;
  pages: { id: ViewId; label: string }[];
  onNavigate: (view: ViewId) => void;
  onClose: () => void;
}

interface Entry {
  key: string;
  kind: 'page' | 'machine' | 'job';
  label: string;
  detail?: string;
  target: ViewId;
}

/** Global command palette (MON-6): pages, machines and jobs from one search box. */
export const CommandPalette: React.FC<CommandPaletteProps> = ({
  open,
  t,
  pages,
  onNavigate,
  onClose,
}) => {
  const tp = t.palette;
  const [query, setQuery] = useState('');
  const [machines, setMachines] = useState<MachineInfo[]>([]);
  const [jobs, setJobs] = useState<JobInfo[]>([]);
  const [index, setIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  useModalFocus(dialogRef, open);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setIndex(0);
    inputRef.current?.focus();
    let cancelled = false;
    void Promise.allSettled([listMachines(false), listJobs()]).then(([m, j]) => {
      if (cancelled) return;
      if (m.status === 'fulfilled') setMachines(m.value.machines);
      if (j.status === 'fulfilled') setJobs(j.value);
    });
    return () => {
      cancelled = true;
    };
  }, [open]);

  const entries = useMemo<Entry[]>(() => {
    const list: Entry[] = pages.map((p) => ({
      key: `page-${p.id}`,
      kind: 'page',
      label: p.label,
      target: p.id,
    }));
    for (const m of machines) {
      const name = m.name ?? m.endpoint ?? m.id;
      list.push({
        key: `machine-${m.id}`,
        kind: 'machine',
        label: name,
        detail: [m.hardware, m.origin].filter(Boolean).join(' · '),
        target: 'machines',
      });
    }
    for (const job of jobs) {
      list.push({
        key: `job-${job.path}`,
        kind: 'job',
        label: job.name,
        detail: job.session ?? undefined,
        target: 'jobs',
      });
    }
    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (e) =>
        e.label.toLowerCase().includes(q) || (e.detail ?? '').toLowerCase().includes(q)
    );
  }, [pages, machines, jobs, query]);

  useEffect(() => {
    setIndex((prev) => Math.min(prev, Math.max(0, entries.length - 1)));
  }, [entries.length]);

  if (!open) return null;

  const select = (entry: Entry) => {
    onNavigate(entry.target);
    onClose();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setIndex((i) => (entries.length ? (i + 1) % entries.length : 0));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setIndex((i) => (entries.length ? (i - 1 + entries.length) % entries.length : 0));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      const entry = entries[index];
      if (entry) select(entry);
    } else if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
    }
  };

  const pageEntries = entries.filter((e) => e.kind === 'page');
  const otherEntries = entries.filter((e) => e.kind !== 'page');

  const renderEntry = (entry: Entry) => {
    const globalIndex = entries.indexOf(entry);
    const Icon = entry.kind === 'page' ? LayoutDashboard : entry.kind === 'machine' ? Server : FileText;
    return (
      <li key={entry.key} role="presentation">
        <button
          type="button"
          role="option"
          aria-selected={globalIndex === index}
          className={`palette-entry ${globalIndex === index ? 'active' : ''}`}
          onMouseEnter={() => setIndex(globalIndex)}
          onClick={() => select(entry)}
        >
          <Icon size={14} aria-hidden="true" />
          <span className="palette-label">{entry.label}</span>
          {entry.detail && <span className="palette-detail">{entry.detail}</span>}
        </button>
      </li>
    );
  };

  return (
    <div
      className="palette-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className="palette"
        role="dialog"
        aria-modal="true"
        aria-label={tp.placeholder}
        data-testid="command-palette"
        tabIndex={-1}
        ref={dialogRef}
        onKeyDown={onKeyDown}
      >
        <div className="palette-input-row">
          <Search size={15} aria-hidden="true" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={tp.placeholder}
            aria-label={tp.placeholder}
            aria-controls="palette-results"
            autoComplete="off"
          />
          <span className="palette-hint">{tp.hint}</span>
        </div>
        <ul id="palette-results" className="palette-results" role="listbox">
          {entries.length === 0 && <li className="palette-empty">{tp.noResults}</li>}
          {pageEntries.length > 0 && (
            <li className="palette-group" role="presentation">
              {tp.pages}
            </li>
          )}
          {pageEntries.map(renderEntry)}
          {otherEntries.map(renderEntry)}
        </ul>
      </div>
    </div>
  );
};
