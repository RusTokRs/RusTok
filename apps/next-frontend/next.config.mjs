import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const apiBaseUrl = (process.env.RUSTOK_API_URL ?? "http://localhost:5150").replace(/\/$/, "");

/** @type {import('next').NextConfig} */
const nextConfig = {
  outputFileTracingRoot: join(__dirname, "../.."),
  reactStrictMode: true,

  transpilePackages: [
    "@rustok/next-security",
    "@rustok/blog-frontend",
    "@rustok/cart-frontend",
    "@rustok/comments-frontend",
    "@rustok/product-frontend",
    "@rustok/product-relations-frontend",
    "@rustok/ui-grid",
    "@rustok/ui-controls",
    "@rustok/richtext",
  ],
  async rewrites() {
    return [
      {
        source: "/api/:path*",
        destination: `${apiBaseUrl}/api/:path*`,
      },
    ];
  },
  turbopack: {
    root: join(__dirname, "../.."),
  },
  webpack(config) {
    config.resolve.alias = {
      ...config.resolve.alias,
      "@": join(__dirname, "src")
    };
    return config;
  },
};

export default nextConfig;
