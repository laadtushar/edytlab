# edytlab — marketing website

Standalone Next.js 16 app for the edytlab marketing site. Lives outside the
pnpm workspace on purpose so it builds standalone, without monorepo gymnastics.

## Stack

- Next.js 16 (App Router) · React 18 · TypeScript 5
- Tailwind CSS 4 (configured in `app/globals.css`) · shadcn/ui (locally vendored primitives)
- GSAP (`gsap` + `@gsap/react`) for entrance and scroll animations, wrapped in `components/motion/`
- lucide-react icons

## Local development

```bash
cd website
pnpm install --ignore-workspace
pnpm dev
```

> The repo root has a pnpm workspace for the desktop app. `website/` is
> intentionally **not** part of that workspace — pass `--ignore-workspace` so
> pnpm resolves dependencies into `website/node_modules/` instead of hoisting
> them to the repo root. CI and the deploy workflow run from `website/` with
> the same flag.

Open http://localhost:3000.

## Production build

```bash
pnpm build
pnpm start   # serves out/ through Cloudflare's runtime (same as pnpm preview)
```

## Quality gates

```bash
pnpm test                # vitest (lib/*.test.ts)
pnpm typecheck           # tsc --noEmit
pnpm build               # production build
pnpm lint                # eslint .
```

CI's `website (test)` job runs all four. `pnpm lint` is `eslint .`, because
Next.js 16 removed `next lint`.

## Deployment (Cloudflare)

The site is a static export served by Cloudflare Workers static assets on the
free plan. `.github/workflows/site-deploy.yml` builds and deploys it on a push
to `main` that touches `website/`, after each release and once a day; it needs
the `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` secrets of the `site-production` environment (deployment branches: `main` only).
`pnpm build` writes `out/` plus its `_redirects` and `_headers`, and
`pnpm preview` serves it locally through Cloudflare's runtime. How it fits
together, and the zone settings it relies on: "Hosting" in
`docs/agents/website.md`.

`siteConfig.url` in `lib/site.ts` is `https://www.edytlab.com`; the apex
`edytlab.com` redirects to it (a Cloudflare Redirect Rule). `app/layout.tsx`
builds `metadataBase` from it and every canonical, `og:url`, sitemap URL and
structured-data URL starts from it. `lib/seo.test.ts` fails if the apex turns
up in the site's own URLs.

## Editing copy

Headline / subtitle / keywords live in `lib/site.ts`. Page sections are split
under `components/landing/`. Each section is a server component that pulls in
small client-only motion wrappers where animation is needed.
