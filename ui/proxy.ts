import { NextResponse } from 'next/server';
import type { NextRequest } from 'next/server';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

// The workspace, found the way the server finds it: RELIE_WORKSPACE, else the pointer in %APPDATA%\Relie\config.json
// (Settings writes it), else relie/workspace (a fresh clone).
function workspace() {
  if (process.env.RELIE_WORKSPACE) return process.env.RELIE_WORKSPACE;
  try {
    const ws = JSON.parse(readFileSync(join(process.env.APPDATA ?? '', 'Relie', 'config.json'), 'utf8')).workspace;
    if (ws) return ws as string;
  } catch {
    // no pointer: running from a fresh clone
  }
  return join(process.cwd(), '..', 'workspace');
}

// The Relie server only answers calls that carry its launch token, which it writes to <workspace>/secrets/api.json
// on every start. Read per request: a restarted server has a new token (and a moved workspace takes effect).
export function proxy(request: NextRequest) {
  const headers = new Headers(request.headers);
  try {
    headers.set('x-relie-token', JSON.parse(readFileSync(join(workspace(), 'secrets', 'api.json'), 'utf8')).token);
  } catch {
    // server not started yet: the call fails with 403 and the UI retries as it does today
  }
  return NextResponse.next({ request: { headers } });
}

export const config = { matcher: '/api/:path*' };
