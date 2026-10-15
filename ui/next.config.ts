import type { NextConfig } from "next";

const nextConfig: NextConfig = {
  // All data + agent runs live in the Rust server (relie/server); Next is just the UI.
  async rewrites() {
    return [{ source: '/api/:path*', destination: `${process.env.RELIE_API || 'http://127.0.0.1:7777'}/:path*` }];
  },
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
