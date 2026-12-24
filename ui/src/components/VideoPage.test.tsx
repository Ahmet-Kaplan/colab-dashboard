import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { VideoPage } from './VideoPage';
import { translations } from '../i18n/translations';
import type { VideoJob } from '../types/api';

const api = vi.hoisted(() => ({
  createVideo: vi.fn(),
  getVideo: vi.fn(),
  cancelVideo: vi.fn(),
  fetchVideoContent: vi.fn(),
}));
vi.mock('../api/video', () => api);

const baseJob = (overrides: Partial<VideoJob> = {}): VideoJob => ({
  id: 'vid-1',
  object: 'video',
  status: 'queued',
  stage: 'queued',
  progress: 0,
  error: null,
  model: 'video-default',
  prompt: 'A paper boat',
  duration_seconds: 2,
  actual_duration_seconds: 2,
  fps: 24,
  frames: 48,
  width: 512,
  height: 320,
  created_at: new Date().toISOString(),
  updated_at: new Date().toISOString(),
  ...overrides,
});

describe('VideoPage', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.createVideo.mockResolvedValue(baseJob());
    api.getVideo.mockResolvedValue(baseJob({ status: 'succeeded', stage: 'finished', progress: 1 }));
    api.cancelVideo.mockResolvedValue(baseJob({ status: 'cancelled', stage: 'cancelled' }));
    api.fetchVideoContent.mockResolvedValue(new Blob(['fake'], { type: 'video/mp4' }));
    if (!URL.createObjectURL) {
      URL.createObjectURL = () => 'blob:video';
      URL.revokeObjectURL = () => undefined;
    }
  });

  it('submits a video request, polls to success and shows the downloadable result', async () => {
    const user = userEvent.setup();
    render(
      <VideoPage apiBaseUrl="http://127.0.0.1:8765/openai/v1" apiKey="router-key-for-test" t={translations.en} />
    );
    expect(screen.getByTestId('video-empty')).toBeInTheDocument();
    await user.type(screen.getByLabelText(translations.en.video.prompt), 'A paper boat on a lake');
    await user.click(screen.getByTestId('video-generate'));
    await waitFor(() => expect(api.createVideo).toHaveBeenCalledTimes(1));
    expect(api.createVideo).toHaveBeenCalledWith(
      'http://127.0.0.1:8765/openai/v1',
      'router-key-for-test',
      expect.objectContaining({
        prompt: 'A paper boat on a lake',
        duration_seconds: 4,
        fps: 24,
        width: 768,
        height: 512,
      })
    );
    await waitFor(() => expect(api.getVideo).toHaveBeenCalled(), { timeout: 2500 });
    await waitFor(() => expect(screen.getByTestId('video-status')).toHaveTextContent('Succeeded'), {
      timeout: 2500,
    });
    expect(screen.getByTestId('video-result')).toHaveTextContent('48');
    await waitFor(() => expect(api.fetchVideoContent).toHaveBeenCalledWith(
      'http://127.0.0.1:8765/openai/v1',
      'router-key-for-test',
      'vid-1'
    ));
  });

  it('cancels a running video job', async () => {
    const user = userEvent.setup();
    api.createVideo.mockResolvedValue(baseJob({ status: 'running', progress: 0.4 }));
    api.getVideo.mockResolvedValue(baseJob({ status: 'running', progress: 0.5 }));
    render(
      <VideoPage apiBaseUrl="http://127.0.0.1:8765/openai/v1" apiKey="router-key-for-test" t={translations.en} />
    );
    await user.type(screen.getByLabelText(translations.en.video.prompt), 'slow');
    await user.click(screen.getByTestId('video-generate'));
    await waitFor(() => expect(screen.getByTestId('video-cancel')).toBeInTheDocument());
    await user.click(screen.getByTestId('video-cancel'));
    await waitFor(() => expect(api.cancelVideo).toHaveBeenCalledWith(
      'http://127.0.0.1:8765/openai/v1',
      'router-key-for-test',
      'vid-1'
    ));
    expect(screen.getByTestId('video-status')).toHaveTextContent('Cancelled');
  });
});
