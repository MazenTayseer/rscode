import { writeFileSync } from "node:fs";

import tailwindcss from "@tailwindcss/vite";
import { tanstackStart } from "@tanstack/react-start/plugin/vite";
import viteReact from "@vitejs/plugin-react";
import { defineConfig } from "vite";

import { brandingFiles } from "./branding-files.ts";
import { origin, publicPaths } from "./src/seo.ts";

const publicDir = brandingFiles();
writeFileSync(
  `${publicDir}/robots.txt`,
  `User-agent: *\nAllow: /\nSitemap: ${origin}/sitemap.xml\n`,
);
writeFileSync(
  `${publicDir}/sitemap.xml`,
  `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
${publicPaths.map((path) => `  <url><loc>${origin}${path}</loc></url>`).join("\n")}
</urlset>
`,
);
export default defineConfig({
  publicDir,
  plugins: [
    tailwindcss(),
    tanstackStart({
      pages: [...publicPaths, "/404/"].map((path) => ({ path })),
      prerender: { enabled: true, crawlLinks: false, failOnError: true },
    }),
    viteReact(),
  ],
  // Shared assets live one level above the Vite root.
  server: { fs: { allow: [".."] } },
  environments: {
    client: { build: { outDir: "out" } },
    ssr: { build: { outDir: ".tanstack/server" } },
  },
});
