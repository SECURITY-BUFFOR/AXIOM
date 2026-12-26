// Markdown preview for the web app: converts with the shared AXIOM dialect (preview mode) and
// sanitises the result before it is shown with v-html.
import DOMPurify from 'dompurify';
import { markdownToHtml, projectUrlResolver } from '@axiom/markdown';

// A private instance, so the hooks below do not affect other users of DOMPurify.
const purifier = DOMPurify(window);

/** Same-origin paths and inline image data; everything else is not loaded in the preview. */
function isLocalImage(src: string): boolean {
  return (src.startsWith('/') && !src.startsWith('//')) || /^data:image\/(png|jpe?g|gif|webp|bmp);/i.test(src);
}

purifier.addHook('afterSanitizeAttributes', (node) => {
  if (node.tagName === 'IMG') {
    const src = node.getAttribute('src') || '';
    if (src && !isLocalImage(src)) {
      // External images do not render in the report either (no network while rendering), and
      // loading them here would leak who is viewing the project.
      node.removeAttribute('src');
      node.removeAttribute('srcset');
      node.setAttribute('title', `External image not loaded: ${src}`);
      node.classList.add('external-image');
    }
  }
  if (node.tagName === 'A') {
    const href = node.getAttribute('href') || '';
    if (/^(https?:|mailto:)/i.test(href)) {
      node.setAttribute('target', '_blank');
      node.setAttribute('rel', 'noopener noreferrer');
    }
  }
});

const SANITIZE_OPTIONS = {
  // Raw HTML must not restyle the app or put working form controls into the page.
  FORBID_TAGS: ['style', 'form', 'button', 'textarea', 'select'],
};

/**
 * Renders markdown as sanitised preview HTML. `imageBase` is the API base of the object the text
 * belongs to (for example `/api/v1/pentestprojects/<id>`); `/images/name/…` and `/files/name/…`
 * URLs resolve against it.
 */
export function renderMarkdown(text: string, imageBase?: string): string {
  if (!text) return '';
  const html = markdownToHtml(text, { mode: 'preview', resolveUrl: imageBase ? projectUrlResolver(imageBase) : undefined });
  return purifier.sanitize(html, SANITIZE_OPTIONS);
}
