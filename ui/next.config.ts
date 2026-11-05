import type { NextConfig } from "next";

// All data + agent runs live in the Rust server (relie/server); Next is just the UI.
// `next build` exports static files to ui/out, which the server serves itself next to /api (one origin).
// `next dev` forwards /api to the server; the browser holds the launch token as a cookie (start.ps1 opens /api/auth).
const dev = process.env.NODE_ENV === 'development';

const nextConfig: NextConfig = {
  output: dev ? undefined : 'export',
  experimental: {
    agentUpgrade: "security",
  },
  ...(dev && {
    async rewrites() {
      return [{ source: '/api/:path*', destination: `${process.env.RELIE_API || 'http://127.0.0.1:7777'}/api/:path*` }];
    },
  }),
  turbopack: {
    rules: {
      "*.css": {
        loaders: ["@tailwindcss/turbopack"],
        as: "*.css",
      },
    },
  },
};

export default nextConfig;
