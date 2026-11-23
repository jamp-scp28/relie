// SSE payload extraction for A2UI v0.9 surface events.
import { parseServerMessage } from './reducer';
import type { ServerMessage } from './types';

const isObj = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);

/**
 * Extract and validate an A2UI v0.9 ServerMessage from an SSE `/api/events` JSON payload
 * for a given `sessionId`. Returns `null` for unrelated events, other sessions, or invalid payloads.
 *
 * Accepted envelopes:
 * - `{ type: 'surface' | 'a2ui', session?: string, sessionId?: string, message?: unknown, payload?: unknown, data?: unknown, ... }`
 * - Raw A2UI v0.9 envelope `{ version: 'v0.9', createSurface | updateComponents | updateDataModel | deleteSurface }`
 */
export function extractSurfaceMessage(raw: unknown, sessionId: string): ServerMessage | null {
  if (!isObj(raw)) return null;

  const targetSession =
    typeof raw.session === 'string'
      ? raw.session
      : typeof raw.sessionId === 'string'
        ? raw.sessionId
        : undefined;
  if (targetSession !== undefined && targetSession !== sessionId) return null;

  if ('type' in raw) {
    if (raw.type !== 'surface' && raw.type !== 'a2ui') return null;
    const candidate = raw.message ?? raw.payload ?? raw.data ?? raw;
    const parsed = parseServerMessage(candidate);
    return parsed.ok ? parsed.message : null;
  }

  const parsed = parseServerMessage(raw);
  return parsed.ok ? parsed.message : null;
}
