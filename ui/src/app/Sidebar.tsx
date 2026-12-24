import React from 'react';
import {
  Boxes,
  Code2,
  FileText,
  Film,
  FolderOpen,
  HardDrive,
  Image as ImageIcon,
  Info,
  LayoutDashboard,
  MessageSquare,
  Plug,
  Route,
  Activity,
  Server,
  Settings,
  Volume2,
} from 'lucide-react';
import type { DashboardState, McpCallRecord, TourSectionId } from '../types/api';
import type { Translations } from '../i18n/translations';
import { isTauriEnv } from '../api/tauri';
import type { ValueStore } from '../store/valueStore';
import { McpAttentionBadge } from './LiveFeedViews';

export type ViewId = TourSectionId | 'router' | 'machines' | 'models' | 'driveCache' | 'jobs' | 'files' | 'video';

interface SidebarProps {
  view: ViewId;
  services: DashboardState['services'];
  activeAssignments: number;
  mcpRecords: ValueStore<McpCallRecord[]>;
  t: Translations;
  onNavigate: (view: ViewId) => void;
  onOpenSnippets: () => void;
}

/** Brand, primary navigation (with live service/MCP indicators) and the snippets shortcut. */
export const Sidebar: React.FC<SidebarProps> = ({
  view,
  services,
  activeAssignments,
  mcpRecords,
  t,
  onNavigate,
  onOpenSnippets,
}) => (
  <aside className="sidebar">
    <div className="sidebar-brand">
      <div className="brand-icon">
        <img src="/app-icon.png" alt="" />
      </div>
      <h1>{t.appName}</h1>
    </div>

    <nav className="sidebar-nav" aria-label={t.appName}>
      <button
        type="button"
        className={`nav-item ${view === 'dashboard' ? 'active' : ''}`}
        aria-current={view === 'dashboard' ? 'page' : undefined}
        onClick={() => onNavigate('dashboard')}
      >
        <LayoutDashboard size={16} />
        <span>{t.nav.dashboard}</span>
      </button>

      <div className="nav-group-label" aria-hidden="true">
        {t.nav.groupStudios}
      </div>
      <button
        type="button"
        className={`nav-item ${view === 'chat' ? 'active' : ''}`}
        aria-current={view === 'chat' ? 'page' : undefined}
        onClick={() => onNavigate('chat')}
      >
        <MessageSquare size={16} />
        <span>{t.nav.chat}</span>
        <span
          className={`nav-dot ${services.qwen_vl.status}`}
          title={t.status[services.qwen_vl.status]}
        />
        <span className="sr-only">{t.status[services.qwen_vl.status]}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'flux' ? 'active' : ''}`}
        aria-current={view === 'flux' ? 'page' : undefined}
        onClick={() => onNavigate('flux')}
      >
        <ImageIcon size={16} />
        <span>{t.nav.flux}</span>
        <span
          className={`nav-dot ${services.flux.status}`}
          title={t.status[services.flux.status]}
        />
        <span className="sr-only">{t.status[services.flux.status]}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'tts' ? 'active' : ''}`}
        aria-current={view === 'tts' ? 'page' : undefined}
        onClick={() => onNavigate('tts')}
      >
        <Volume2 size={16} />
        <span>{t.nav.tts}</span>
        <span
          className={`nav-dot ${services.tts_tr.status}`}
          title={t.status[services.tts_tr.status]}
        />
        <span className="sr-only">{t.status[services.tts_tr.status]}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'video' ? 'active' : ''}`}
        aria-current={view === 'video' ? 'page' : undefined}
        data-testid="nav-video"
        onClick={() => onNavigate('video')}
      >
        <Film size={16} />
        <span>{t.nav.video}</span>
      </button>

      <div className="nav-group-label" aria-hidden="true">
        {t.nav.groupSystem}
      </div>

      <button
        type="button"
        className={`nav-item ${view === 'models' ? 'active' : ''}`}
        aria-current={view === 'models' ? 'page' : undefined}
        data-testid="nav-models"
        onClick={() => onNavigate('models')}
      >
        <Boxes size={16} />
        <span>{t.nav.models}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'driveCache' ? 'active' : ''}`}
        aria-current={view === 'driveCache' ? 'page' : undefined}
        data-testid="nav-drive-cache"
        onClick={() => onNavigate('driveCache')}
      >
        <HardDrive size={16} />
        <span>{t.nav.driveCache}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'machines' ? 'active' : ''}`}
        aria-current={view === 'machines' ? 'page' : undefined}
        data-testid="nav-machines"
        onClick={() => onNavigate('machines')}
      >
        <Server size={16} />
        <span>{t.nav.machines}</span>
        {activeAssignments > 0 && (
          <span className="nav-count">{activeAssignments}</span>
        )}
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'jobs' ? 'active' : ''}`}
        aria-current={view === 'jobs' ? 'page' : undefined}
        data-testid="nav-jobs"
        onClick={() => onNavigate('jobs')}
      >
        <Activity size={16} />
        <span>{t.nav.jobs}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'files' ? 'active' : ''}`}
        aria-current={view === 'files' ? 'page' : undefined}
        data-testid="nav-files"
        onClick={() => onNavigate('files')}
      >
        <FolderOpen size={16} />
        <span>{t.nav.files}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'router' ? 'active' : ''}`}
        aria-current={view === 'router' ? 'page' : undefined}
        data-tour="topbar-api"
        onClick={() => onNavigate('router')}
      >
        <Route size={16} />
        <span>{t.nav.router}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'mcp' ? 'active' : ''}`}
        aria-current={view === 'mcp' ? 'page' : undefined}
        onClick={() => onNavigate('mcp')}
      >
        <Plug size={16} />
        <span>{t.nav.mcp}</span>
        <McpAttentionBadge records={mcpRecords} />
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'logs' ? 'active' : ''}`}
        aria-current={view === 'logs' ? 'page' : undefined}
        onClick={() => onNavigate('logs')}
      >
        <FileText size={16} />
        <span>{t.nav.logs}</span>
      </button>

      <button
        type="button"
        className={`nav-item ${view === 'settings' ? 'active' : ''}`}
        aria-current={view === 'settings' ? 'page' : undefined}
        onClick={() => onNavigate('settings')}
      >
        <Settings size={16} />
        <span>{t.nav.settings}</span>
      </button>
    </nav>

    <div className="sidebar-footer">
      {!isTauriEnv() && (
        <div className="mock-banner">
          <Info size={13} />
          <span>{t.topbar.mockMode}</span>
        </div>
      )}
      <button type="button" className="btn" onClick={() => onOpenSnippets()}>
        <Code2 size={14} />
        {t.dashboard.apiSnippets}
      </button>
    </div>
  </aside>
);
