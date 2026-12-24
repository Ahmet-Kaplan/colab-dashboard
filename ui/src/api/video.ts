import type { VideoJob, VideoJobRequest } from '../types/api';
import { buildAuthHeaders, isTauriEnv } from './client';
import { mockDelay } from './mock';

/** Async video API client (CDX-8). Calls the local router `/openai/v1/videos` endpoints. */

const mockJobs: Record<string, VideoJob> = {};
let mockCounter = 0;

async function parseError(resp: Response): Promise<Error> {
  const text = await resp.text().catch(() => '');
  try {
    const json = JSON.parse(text);
    const message = json?.error?.message || text || `HTTP ${resp.status}`;
    const code = json?.error?.code ? `${json.error.code}: ` : '';
    return new Error(`${code}${message}`);
  } catch {
    return new Error(text || `HTTP ${resp.status}`);
  }
}

function mockJob(id: string, request: VideoJobRequest): VideoJob {
  const now = new Date().toISOString();
  const frames = Math.max(1, Math.round(request.duration_seconds * request.fps));
  return {
    id,
    object: 'video',
    status: 'queued',
    stage: 'queued',
    progress: 0,
    error: null,
    model: request.model ?? 'video-default',
    prompt: request.prompt,
    duration_seconds: request.duration_seconds,
    actual_duration_seconds: frames / request.fps,
    fps: request.fps,
    frames,
    width: request.width,
    height: request.height,
    created_at: now,
    updated_at: now,
  };
}

export async function createVideo(
  baseUrl: string,
  apiKey: string | null | undefined,
  request: VideoJobRequest
): Promise<VideoJob> {
  if (!isTauriEnv()) {
    await mockDelay(40);
    const id = `mock-video-${++mockCounter}`;
    const job = mockJob(id, request);
    mockJobs[id] = job;
    return job;
  }
  const resp = await fetch(`${baseUrl}/videos`, {
    method: 'POST',
    headers: buildAuthHeaders(apiKey),
    body: JSON.stringify(request),
  });
  if (!resp.ok) throw await parseError(resp);
  return resp.json();
}

export async function getVideo(
  baseUrl: string,
  apiKey: string | null | undefined,
  id: string
): Promise<VideoJob> {
  if (!isTauriEnv()) {
    await mockDelay(20);
    const job = mockJobs[id];
    if (!job) throw new Error('video_not_found: Video job not found');
    const next: VideoJob = {
      ...job,
      status:
        job.status === 'queued'
          ? 'running'
          : job.status === 'running'
            ? 'succeeded'
            : job.status,
      stage: job.status === 'queued' ? 'generating' : 'finished',
      progress: job.status === 'queued' ? 0.4 : 1,
      updated_at: new Date().toISOString(),
    };
    mockJobs[id] = next;
    return next;
  }
  const resp = await fetch(`${baseUrl}/videos/${encodeURIComponent(id)}`, {
    headers: buildAuthHeaders(apiKey),
  });
  if (!resp.ok) throw await parseError(resp);
  return resp.json();
}

export async function cancelVideo(
  baseUrl: string,
  apiKey: string | null | undefined,
  id: string
): Promise<VideoJob> {
  if (!isTauriEnv()) {
    await mockDelay(20);
    const job = mockJobs[id];
    if (!job) throw new Error('video_not_found: Video job not found');
    mockJobs[id] = { ...job, status: 'cancelled', stage: 'cancelled' };
    return mockJobs[id];
  }
  const resp = await fetch(`${baseUrl}/videos/${encodeURIComponent(id)}`, {
    method: 'DELETE',
    headers: buildAuthHeaders(apiKey),
  });
  if (!resp.ok) throw await parseError(resp);
  return resp.json();
}

export async function fetchVideoContent(
  baseUrl: string,
  apiKey: string | null | undefined,
  id: string
): Promise<Blob> {
  if (!isTauriEnv()) {
    await mockDelay(20);
    return new Blob([new Uint8Array([0, 0, 0, 24, 102, 116, 121, 112])], { type: 'video/mp4' });
  }
  const resp = await fetch(`${baseUrl}/videos/${encodeURIComponent(id)}/content`, {
    headers: buildAuthHeaders(apiKey),
  });
  if (!resp.ok) throw await parseError(resp);
  return resp.blob();
}
