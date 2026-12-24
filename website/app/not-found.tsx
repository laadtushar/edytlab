import type { Metadata } from "next";
import Link from "next/link";
import { BookOpen, Home, Newspaper } from "lucide-react";

import { PageShell } from "@/components/landing/page-shell";
import { Button } from "@/components/ui/button";

// Without this file Next serves its built-in 404, which sets black text on
// the site's dark body (about 1.1:1, #1347). This one uses the site's own
// header, footer and colours. The static export writes it as out/404.html.
export const metadata: Metadata = {
  title: "Page not found",
  robots: { index: false, follow: true },
};

export default function NotFound() {
  return (
    <PageShell
      eyebrow="404"
      title="This page could not be found"
      lead="The address may be mistyped, or the page may have moved. These links lead back into the site."
    >
      <div className="mt-10 flex flex-col gap-3 sm:flex-row">
        <Button asChild>
          <Link href="/">
            <Home />
            Go to the home page
          </Link>
        </Button>
        <Button asChild variant="outline">
          <Link href="/docs">
            <BookOpen />
            Read the docs
          </Link>
        </Button>
        <Button asChild variant="outline">
          <Link href="/blog">
            <Newspaper />
            Blog
          </Link>
        </Button>
      </div>
    </PageShell>
  );
}
