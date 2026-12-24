import React from 'react';

// Secondary views are code-split so the dashboard boots without loading them.
export const ChatPlayground = React.lazy(() =>
  import('../components/ChatPlayground').then((m) => ({ default: m.ChatPlayground }))
);
export const FluxPlayground = React.lazy(() =>
  import('../components/FluxPlayground').then((m) => ({ default: m.FluxPlayground }))
);
export const TtsPlayground = React.lazy(() =>
  import('../components/TtsPlayground').then((m) => ({ default: m.TtsPlayground }))
);
export const McpPage = React.lazy(() =>
  import('../components/McpPage').then((m) => ({ default: m.McpPage }))
);
export const RouterPage = React.lazy(() =>
  import('../components/RouterPage').then((m) => ({ default: m.RouterPage }))
);
export const MachinesPage = React.lazy(() =>
  import('../components/MachinesPage').then((m) => ({ default: m.MachinesPage }))
);
export const ModelsPage = React.lazy(() =>
  import('../components/ModelsPage').then((m) => ({ default: m.ModelsPage }))
);
export const DriveCachePage = React.lazy(() =>
  import('../components/DriveCachePage').then((m) => ({ default: m.DriveCachePage }))
);
export const LogsPage = React.lazy(() =>
  import('../components/LogsPage').then((m) => ({ default: m.LogsPage }))
);
export const SettingsPage = React.lazy(() =>
  import('../components/SettingsPage').then((m) => ({ default: m.SettingsPage }))
);
export const JobsPage = React.lazy(() =>
  import('../components/JobsPage').then((m) => ({ default: m.JobsPage }))
);
export const FilesPage = React.lazy(() =>
  import('../components/FilesPage').then((m) => ({ default: m.FilesPage }))
);
export const VideoPage = React.lazy(() =>
  import('../components/VideoPage').then((m) => ({ default: m.VideoPage }))
);
