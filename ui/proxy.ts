import { NextResponse } from 'next/server';
import type { NextRequest } from 'next/server';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

// The Relie server only answers calls that carry its launch token, which it writes to workspace/secrets/api.json
// on every start. Read per request: a restarted server has a new token.
const apiFile = join(process.env.RELIE_WORKSPACE || join(process.cwd(), '..', 'workspace'), 'secrets', 'api.json');

export function proxy(request: NextRequest) {
  const headers = new Headers(request.headers);
  try {
    headers.set('x-relie-token', JSON.parse(readFileSync(apiFile, 'utf8')).token);
  } catch {
    // server not started yet: the call fails with 403 and the UI retries as it does today
  }
  return NextResponse.next({ request: { headers } });
}

export const config = { matcher: '/api/:path*' };
