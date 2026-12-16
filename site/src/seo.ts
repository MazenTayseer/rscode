import { downloadUrl } from "./branding.ts";

export const origin = "https://rscode.app";
export const publicPaths = ["/", "/branding/"] as const;

export function pageHead(
  path: (typeof publicPaths)[number] | "/404",
  title: string,
  description: string,
) {
  const missing = path === "/404";
  const branding = path === "/branding/";
  const url = origin + path;
  const image = origin + downloadUrl(branding ? "readme-editor.png" : "social-preview.png");
  const alt = branding
    ? "RSCode editing Rust source code"
    : "RSCode logo and the words Visual Studio Code, rebuilt in Rust";
  return {
    meta: [
      { title },
      { name: "description", content: description },
      { name: "robots", content: missing ? "noindex" : "index, follow, max-image-preview:large" },
      { property: "og:type", content: "website" },
      { property: "og:site_name", content: "RSCode" },
      { property: "og:locale", content: "en_US" },
      { property: "og:title", content: title },
      { property: "og:description", content: description },
      { property: "og:url", content: url },
      { property: "og:image", content: image },
      { property: "og:image:type", content: "image/png" },
      { property: "og:image:width", content: branding ? "2368" : "1280" },
      { property: "og:image:height", content: branding ? "1480" : "640" },
      { property: "og:image:alt", content: alt },
      { name: "twitter:card", content: "summary_large_image" },
      { name: "twitter:title", content: title },
      { name: "twitter:description", content: description },
      { name: "twitter:image", content: image },
      { name: "twitter:image:alt", content: alt },
    ],
    links: missing ? [] : [{ rel: "canonical", href: url }],
    scripts: missing
      ? []
      : [
          {
            type: "application/ld+json",
            children: JSON.stringify({
              "@context": "https://schema.org",
              "@type": branding ? "CollectionPage" : "WebPage",
              name: title,
              description,
              url,
              image,
              inLanguage: "en",
              isPartOf: { "@type": "WebSite", name: "RSCode", url: origin + "/" },
              ...(!branding && {
                mainEntity: {
                  "@type": "SoftwareApplication",
                  name: "RSCode",
                  url,
                  image,
                  description,
                  applicationCategory: "DeveloperApplication",
                  operatingSystem: ["macOS", "Linux", "Windows"],
                  downloadUrl: "https://github.com/rokartur/rscode/releases",
                  offers: { "@type": "Offer", price: 0, priceCurrency: "USD" },
                },
              }),
            }),
          },
        ],
  };
}
