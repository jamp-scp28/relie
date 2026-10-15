import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // All data + agent runs live in the Rust server (relie/server); Next is just the UI.
  async rewrites() {
    return [{ source: '/api/:path*', destination: `${process.env.RELIE_API || 'http://127.0.0.1:7777'}/:path*` }];
  },
  // proxy.ts buffers request bodies; past this size it would cut uploads off (the server allows the same: UPLOAD_MAX).
  experimental: { proxyClientMaxBodySize: '200mb' },
  cacheComponents: true,
  partialPrefetching: true,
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
