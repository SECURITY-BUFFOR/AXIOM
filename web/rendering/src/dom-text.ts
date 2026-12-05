// Visible text of an element for titles in lists and references.

/** Text of the element without footnotes and KaTeX's MathML copy, whitespace collapsed. */
export function elementTitle(el: Element): string {
  const clone = el.cloneNode(true) as Element;
  for (const hidden of Array.from(clone.querySelectorAll('footnote, .footnote-call-separator, .katex-mathml'))) {
    hidden.remove();
  }
  return (clone.textContent ?? '').replace(/\s+/g, ' ').trim();
}
