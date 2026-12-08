# SEO Admin

The SEO module owns this package's Next.js index-delivery panel and its
sidebar registration. The host mounts the panel at `/dashboard/seo` and
imports `@rustok/seo-admin/register` during composition. The registry uses
the `seo` module slug, so disabled tenants do not see a sidebar link.
