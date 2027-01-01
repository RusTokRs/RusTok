import { withSentryConfig } from '@sentry/nextjs/config';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

/** @type {import('next').NextConfig} */
const baseConfig = {
  // Keep the received origin for exact same-origin checks in admin gateways.
  // Normalized NextRequest URLs rewrite loopback IP hosts to localhost.
  skipProxyUrlNormalize: true,
  output: 'standalone',
  outputFileTracingRoot: path.resolve(__dirname, '../..'),

  async rewrites() {
    const apiBaseUrl = (
      process.env.RUSTOK_API_URL ??
      process.env.NEXT_PUBLIC_API_URL ??
      'http://localhost:5150'
    ).replace(/\/+$/, '');
    return [
      {
        source: '/api/graphql',
        destination: `${apiBaseUrl}/api/graphql`
      },
      {
        // Media verifies the asset, tenant and checksum itself.
        source: '/api/media/public/images/:assetId/:checksum',
        destination: `${apiBaseUrl}/api/media/public/images/:assetId/:checksum`
      }
    ];
  },
  images: {
    remotePatterns: [
      {
        protocol: 'https',
        hostname: 'api.slingacademy.com',
        port: ''
      }
    ]
  },
  transpilePackages: [
    '@rustok/next-security',
    'geist',
    '@rustok/ai-admin',
    '@rustok/blog-admin',
    '@rustok/backup-admin',
    '@rustok/cache-admin',
    '@rustok/commerce-admin',
    '@rustok/email-admin',
    '@rustok/events-admin',
    '@rustok/forum-admin',
    '@rustok/iggy-connector-admin',
    '@rustok/mcp-admin',
    '@rustok/product-admin',
    '@rustok/ui-grid',
    '@rustok/ui-controls',
    '@rustok/rbac-admin',
    '@rustok/richtext',
    '@rustok/search-admin',
    '@rustok/tenant-admin',
    '@rustok/translation-admin',
    '@rustok/automation-admin',
    '@rustok/workflow-admin'
  ],
  turbopack: {
    root: path.resolve(__dirname, '../..').replace(/\\/g, '/'),
    resolveAlias: {
      '@rustok/next-fluent': './node_modules/@rustok/next-fluent'
    }
  },
  webpack(config) {
    // Allow @rustok/blog-admin (and other local crate UI packages) to resolve
    // the host application's path aliases (@/*, @/shared/*, etc.) so they can
    // import shared UI components without duplicating them in each package.
    config.resolve.alias = {
      ...config.resolve.alias,
      '@': path.resolve(__dirname, 'src'),
      '@/shared': path.resolve(__dirname, 'src/shared'),
      '@/entities': path.resolve(__dirname, 'src/entities'),
      '@/widgets': path.resolve(__dirname, 'src/widgets'),
      '@/modules': path.resolve(__dirname, 'src/modules'),
      '@/types': path.resolve(__dirname, 'src/types'),
      '@/lib': path.resolve(__dirname, 'src/lib'),
      '@/components': path.resolve(__dirname, 'src/components'),
      '@/config': path.resolve(__dirname, 'src/config'),
      '@/constants': path.resolve(__dirname, 'src/constants'),
      '@/hooks': path.resolve(__dirname, 'src/hooks')
    };
    return config;
  }
};

let configWithPlugins = baseConfig;

// Conditionally enable Sentry configuration
if (!process.env.NEXT_PUBLIC_SENTRY_DISABLED) {
  configWithPlugins = withSentryConfig(configWithPlugins, {
    // For all available options, see:
    // https://www.npmjs.com/package/@sentry/webpack-plugin#options
    // FIXME: Add your Sentry organization and project names
    org: process.env.NEXT_PUBLIC_SENTRY_ORG,
    project: process.env.NEXT_PUBLIC_SENTRY_PROJECT,
    // Only print logs for uploading source maps in CI
    silent: !process.env.CI,

    // For all available options, see:
    // https://docs.sentry.io/platforms/javascript/guides/nextjs/manual-setup/

    // Upload a larger set of source maps for prettier stack traces (increases build time)
    widenClientFileUpload: true,

    webpack: {
      reactComponentAnnotation: {
        enabled: true
      },
      treeshake: {
        removeDebugLogging: true
      }
    },

    // Route browser requests to Sentry through a Next.js rewrite to circumvent ad-blockers.
    // This can increase your server load as well as your hosting bill.
    // Note: Check that the configured route will not match with your Next.js middleware, otherwise reporting of client-
    // side errors will fail.
    tunnelRoute: '/monitoring',

    // Disable Sentry telemetry
    telemetry: false
  });
}

export default configWithPlugins;
