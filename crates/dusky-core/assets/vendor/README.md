# Bundled browser renderers

Pinned upstream distributions, embedded in Dusky and served locally. No runtime CDN
requests. Preserve the adjacent licence files when updating.

| Library | Version | Distribution |
| --- | --- | --- |
| Marked | 18.2.0 | https://cdn.jsdelivr.net/npm/marked@18.2.0/lib/marked.umd.js |
| DOMPurify | 3.4.17 | https://cdn.jsdelivr.net/npm/dompurify@3.4.17/dist/purify.min.js |
| Mermaid | 12.3.0 | https://cdn.jsdelivr.net/npm/mermaid@12.3.0/dist/mermaid.min.js |

Markdown HTML is sanitised before insertion. Mermaid uses strict security, fixed
configuration and SVG text labels; generated SVG is sanitised again. Documents
retain a Source view and malformed diagrams retain their source in Preview.
