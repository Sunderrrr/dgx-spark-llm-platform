/* DOM-free preview text for the OCR history list.
 *
 * History labels are rendered on the server (SSR) and again in the browser
 * while React hydrates the page. They used to go through `parseOcrBlocks`,
 * which needs `DOMParser`: the server had no DOM and rendered "(empty)", the
 * browser rendered the real preview, and React threw a hydration error (#418)
 * on every /ocr load. This module keeps the preview a pure string
 * transformation — no `DOMParser`, no `window`, no `document` — so both
 * renders always produce the same text.
 *
 * The full result view (overlay boxes, coordinates, Markdown copy) still uses
 * the DOM parsers in `app/(app)/ocr/OcrPage.tsx` on the client. */

export const OCR_PREVIEW_MAX_LENGTH = 80;

/** baidu/Unlimited-OCR line: "<label> [x1, y1, x2, y2]text". Shared with the
 *  result view so the preview and the block parser agree on the format. */
export const UNLIMITED_OCR_LINE_RE =
  /^(\S+)\s*\[\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*\](.*)$/;

// Named entities the OCR output can carry: markup basics, French accents
// (chandra emits UTF-8, but models sometimes escape it), common symbols and
// Greek letters from equations. Numeric entities are decoded separately.
const NAMED_ENTITIES: Record<string, string> = {
  amp: "&",
  lt: "<",
  gt: ">",
  quot: '"',
  apos: "'",
  nbsp: "\u00a0",
  copy: "\u00a9",
  reg: "\u00ae",
  trade: "\u2122",
  euro: "\u20ac",
  pound: "\u00a3",
  yen: "\u00a5",
  cent: "\u00a2",
  deg: "\u00b0",
  plusmn: "\u00b1",
  times: "\u00d7",
  divide: "\u00f7",
  micro: "\u00b5",
  para: "\u00b6",
  sect: "\u00a7",
  middot: "\u00b7",
  bull: "\u2022",
  hellip: "\u2026",
  ndash: "\u2013",
  mdash: "\u2014",
  lsquo: "\u2018",
  rsquo: "\u2019",
  ldquo: "\u201c",
  rdquo: "\u201d",
  laquo: "\u00ab",
  raquo: "\u00bb",
  frac12: "\u00bd",
  frac14: "\u00bc",
  frac34: "\u00be",
  sup1: "\u00b9",
  sup2: "\u00b2",
  sup3: "\u00b3",
  ordm: "\u00ba",
  ordf: "\u00aa",
  shy: "\u00ad",
  ensp: "\u2002",
  emsp: "\u2003",
  thinsp: "\u2009",
  zwnj: "\u200c",
  zwj: "\u200d",
  lrm: "\u200e",
  rlm: "\u200f",
  dagger: "\u2020",
  Dagger: "\u2021",
  permil: "\u2030",
  prime: "\u2032",
  Prime: "\u2033",
  larr: "\u2190",
  uarr: "\u2191",
  rarr: "\u2192",
  darr: "\u2193",
  harr: "\u2194",
  minus: "\u2212",
  infin: "\u221e",
  sum: "\u2211",
  prod: "\u220f",
  radic: "\u221a",
  int: "\u222b",
  asymp: "\u2248",
  equiv: "\u2261",
  ne: "\u2260",
  le: "\u2264",
  ge: "\u2265",
  prop: "\u221d",
  forall: "\u2200",
  exist: "\u2203",
  empty: "\u2205",
  isin: "\u2208",
  notin: "\u2209",
  sub: "\u2282",
  sup: "\u2283",
  sube: "\u2286",
  supe: "\u2287",
  cap: "\u2229",
  cup: "\u222a",
  and: "\u2227",
  or: "\u2228",
  not: "\u00ac",
  alpha: "\u03b1",
  beta: "\u03b2",
  gamma: "\u03b3",
  delta: "\u03b4",
  epsilon: "\u03b5",
  zeta: "\u03b6",
  eta: "\u03b7",
  theta: "\u03b8",
  iota: "\u03b9",
  kappa: "\u03ba",
  lambda: "\u03bb",
  mu: "\u03bc",
  nu: "\u03bd",
  xi: "\u03be",
  omicron: "\u03bf",
  pi: "\u03c0",
  rho: "\u03c1",
  sigma: "\u03c3",
  tau: "\u03c4",
  upsilon: "\u03c5",
  phi: "\u03c6",
  chi: "\u03c7",
  psi: "\u03c8",
  omega: "\u03c9",
  Gamma: "\u0393",
  Delta: "\u0394",
  Theta: "\u0398",
  Lambda: "\u039b",
  Xi: "\u039e",
  Pi: "\u03a0",
  Sigma: "\u03a3",
  Phi: "\u03a6",
  Psi: "\u03a8",
  Omega: "\u03a9",
  // French and other Latin accents, lowercase and uppercase.
  agrave: "\u00e0",
  Agrave: "\u00c0",
  acirc: "\u00e2",
  Acirc: "\u00c2",
  auml: "\u00e4",
  Auml: "\u00c4",
  aelig: "\u00e6",
  AElig: "\u00c6",
  ccedil: "\u00e7",
  Ccedil: "\u00c7",
  egrave: "\u00e8",
  Egrave: "\u00c8",
  eacute: "\u00e9",
  Eacute: "\u00c9",
  ecirc: "\u00ea",
  Ecirc: "\u00ca",
  euml: "\u00eb",
  Euml: "\u00cb",
  igrave: "\u00ec",
  Igrave: "\u00cc",
  icirc: "\u00ee",
  Icirc: "\u00ce",
  iuml: "\u00ef",
  Iuml: "\u00cf",
  ntilde: "\u00f1",
  Ntilde: "\u00d1",
  ograve: "\u00f2",
  Ograve: "\u00d2",
  ocirc: "\u00f4",
  Ocirc: "\u00d4",
  ouml: "\u00f6",
  Ouml: "\u00d6",
  oelig: "\u0153",
  OElig: "\u0152",
  szlig: "\u00df",
  ugrave: "\u00f9",
  Ugrave: "\u00d9",
  ucirc: "\u00fb",
  Ucirc: "\u00db",
  uuml: "\u00fc",
  Uuml: "\u00dc",
  yuml: "\u00ff",
  Yuml: "\u0178",
};

const ENTITY_RE = /&(#(?:[xX][0-9a-fA-F]+|\d+)|[a-zA-Z][a-zA-Z0-9]+);/g;

function decodeNumericEntity(body: string): string | null {
  const hex = body[1] === "x" || body[1] === "X";
  const codePoint = parseInt(body.slice(hex ? 2 : 1), hex ? 16 : 10);
  if (!Number.isFinite(codePoint) || codePoint <= 0 || codePoint > 0x10ffff) return null;
  // Lone surrogates are not valid code points; leave the entity untouched.
  if (codePoint >= 0xd800 && codePoint <= 0xdfff) return null;
  return String.fromCodePoint(codePoint);
}

/** Decode the usual HTML entities (named and numeric) in a single pass, so
 *  `&amp;lt;` stays `&lt;` instead of being decoded twice. */
export function decodeHtmlEntities(text: string): string {
  if (!text || !text.includes("&")) return text;
  return text.replace(ENTITY_RE, (match: string, body: string) => {
    if (body.startsWith("#")) return decodeNumericEntity(body) ?? match;
    // Only the entities listed above decode: a bare lookup would resolve
    // inherited Object.prototype names (`&toString;`, `&constructor;`).
    return Object.prototype.hasOwnProperty.call(NAMED_ENTITIES, body)
      ? NAMED_ENTITIES[body]
      : match;
  });
}

const HTML_TAG_RE = /<(\/?)([a-zA-Z][a-zA-Z0-9:-]*)((?:"[^"]*"|'[^']*'|[^'">])*)>/y;
const ATTR_RE = /([^\s=/>]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'=<>`]+)))?/g;
// A preview only needs the first few words. Bounding a tag scan and the
// per-block capture keeps malformed or truncated OCR output linear: a lone
// "<" with no ">" used to rescan the rest of the string on every iteration.
const MAX_TAG_LENGTH = 4096;
const MAX_BLOCK_CAPTURE = 4096;

/** Index of the ">" closing a tag that starts at `start`, ignoring ">" inside
 *  quoted attribute values, or -1 when the tag is malformed or longer than
 *  MAX_TAG_LENGTH. Linear in the scanned window, so a truncated stream cannot
 *  turn the parser quadratic. */
function findTagEnd(html: string, start: number): number {
  let quote = "";
  const limit = Math.min(html.length, start + MAX_TAG_LENGTH + 1);
  for (let j = start + 1; j < limit; j += 1) {
    const ch = html[j];
    if (quote) {
      if (ch === quote) quote = "";
    } else if (ch === '"' || ch === "'") {
      quote = ch;
    } else if (ch === ">") {
      return j;
    }
  }
  return -1;
}

const VOID_TAGS = new Set([
  "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta",
  "param", "source", "track", "wbr",
]);
const RAW_TEXT_TAGS = new Set(["script", "style", "template"]);
const STRUCTURAL_TAGS = new Set(["html", "body"]);
// Tags that separate words in the preview: block containers, table cells and
// line breaks. Inline formatting (b, i, sup, span, a…) must not insert a space
// or "<b>Fact</b>ure" would read "Fact ure".
const BLOCK_TAGS = new Set([
  "address", "article", "aside", "blockquote", "br", "caption", "dd", "div",
  "dl", "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2",
  "h3", "h4", "h5", "h6", "header", "hr", "li", "main", "nav", "ol", "p", "pre",
  "section", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
]);

function parseAttributes(raw: string): Map<string, string> {
  const attrs = new Map<string, string>();
  ATTR_RE.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = ATTR_RE.exec(raw)) !== null) {
    const name = match[1].toLowerCase();
    if (!name) continue;
    const value = match[2] ?? match[3] ?? match[4] ?? "";
    attrs.set(name, decodeHtmlEntities(value));
  }
  return attrs;
}

function normalizePreviewText(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

type OpenTag = { tag: string; blockIndex: number | null };

/** Text of each top-level chandra block (`<div data-bbox="…">…</div>`), in
 *  document order, whitespace-normalised. Nested blocks are part of their
 *  parent's text, exactly as `:scope > div[data-bbox]` + `textContent` did. */
export function extractChandraBlockTexts(html: string): string[] {
  if (!html) return [];
  const blocks: string[] = [];
  const stack: OpenTag[] = [];
  let currentBlock: number | null = null;
  let capture = "";
  let i = 0;

  const atTopLevel = () => stack.every((entry) => STRUCTURAL_TAGS.has(entry.tag));
  const appendText = (raw: string) => {
    if (!raw || currentBlock === null || capture.length >= MAX_BLOCK_CAPTURE) return;
    const room = MAX_BLOCK_CAPTURE - capture.length;
    capture += decodeHtmlEntities(raw.length > room ? raw.slice(0, room) : raw);
  };
  const appendSeparator = () => {
    if (currentBlock !== null && capture.length < MAX_BLOCK_CAPTURE) capture += " ";
  };
  const finishBlock = (index: number) => {
    blocks[index] = normalizePreviewText(capture);
    if (currentBlock === index) {
      currentBlock = null;
      capture = "";
    }
  };

  while (i < html.length) {
    const lt = html.indexOf("<", i);
    if (lt < 0) {
      appendText(html.slice(i));
      break;
    }
    if (lt > i) appendText(html.slice(i, lt));

    if (html.startsWith("<!--", lt)) {
      const end = html.indexOf("-->", lt + 4);
      if (end < 0) break;
      i = end + 3;
      continue;
    }
    if (html.startsWith("<!", lt) || html.startsWith("<?", lt)) {
      const end = html.indexOf(">", lt + 2);
      if (end < 0) break;
      i = end + 1;
      continue;
    }

    // A tag needs a closing ">" outside quotes, within MAX_TAG_LENGTH; if
    // there is none, fall back to the next ">" (a literal "< 5" never enters,
    // because it does not start a tag) so a stray quote cannot abort the rest.
    const nextChar = html[lt + 1] ?? "";
    if (!/[a-zA-Z/!?]/.test(nextChar)) {
      // A lone "<" (e.g. "prix < 5 € l'unité") is text, not a tag.
      appendText("<");
      i = lt + 1;
      continue;
    }
    let gt = findTagEnd(html, lt);
    if (gt < 0) {
      const fallback = html.indexOf(">", lt + 1);
      if (fallback < 0) {
        appendText(html.slice(lt));
        break;
      }
      gt = fallback;
    }

    HTML_TAG_RE.lastIndex = lt;
    const match = HTML_TAG_RE.exec(html);
    if (!match) {
      // A lone "<" (e.g. "1 < 2") is text, not a tag.
      appendText("<");
      i = lt + 1;
      continue;
    }
    i = HTML_TAG_RE.lastIndex;
    const isClosing = match[1] === "/";
    const tag = match[2].toLowerCase();
    const rawAttrs = match[3] ?? "";

    if (isClosing) {
      // Unclosed children are closed with their parent, like an HTML parser
      // does on a block close (`<p>text</div>`). A stray closer is ignored.
      let openIndex = -1;
      for (let k = stack.length - 1; k >= 0; k -= 1) {
        if (stack[k].tag === tag) {
          openIndex = k;
          break;
        }
      }
      if (openIndex < 0) continue;
      if (BLOCK_TAGS.has(tag)) appendSeparator();
      for (let k = stack.length - 1; k >= openIndex; k -= 1) {
        const entry = stack[k];
        stack.pop();
        if (entry.blockIndex !== null) finishBlock(entry.blockIndex);
      }
      continue;
    }

    const selfClosing = /\/\s*$/.test(rawAttrs);
    if (RAW_TEXT_TAGS.has(tag) && !selfClosing) {
      const close = new RegExp(`</${tag}\\s*>`, "i").exec(html.slice(i));
      i = close ? i + close.index + close[0].length : html.length;
      continue;
    }
    const attrs = parseAttributes(selfClosing ? rawAttrs.replace(/\/\s*$/, "") : rawAttrs);

    if (tag === "div" && attrs.has("data-bbox") && currentBlock === null && atTopLevel()) {
      const index = blocks.length;
      blocks.push("");
      currentBlock = index;
      capture = "";
      appendSeparator();
      if (selfClosing) finishBlock(index);
      else stack.push({ tag, blockIndex: index });
      continue;
    }

    if (BLOCK_TAGS.has(tag)) appendSeparator();
    if (VOID_TAGS.has(tag) || selfClosing) continue;
    stack.push({ tag, blockIndex: null });
  }

  if (currentBlock !== null) finishBlock(currentBlock);
  return blocks;
}

/** Text of each line of a baidu/Unlimited-OCR result: the text after the
 *  `<label> [x1, y1, x2, y2]` coordinates, or the whole line when it carries
 *  no coordinates (plain text fallback). */
export function extractUnlimitedOcrTexts(raw: string): string[] {
  if (!raw) return [];
  const texts: string[] = [];
  for (const line of raw.split(/\r?\n/)) {
    const match = line.match(UNLIMITED_OCR_LINE_RE);
    const text = normalizePreviewText(match ? match[6] : line);
    if (text) texts.push(text);
  }
  return texts;
}

/** True when the raw OCR result carries Chandra blocks (`<div data-bbox …>`),
 *  with or without an equals sign, in any attribute order/case. Shared with
 *  the full result renderer so preview and result agree on the format.
 *  Linear and bounded: each candidate tag is scanned at most MAX_TAG_LENGTH
 *  characters, with ">" inside quoted attributes ignored, so repeated or
 *  truncated `<div` fragments cannot stall an OCR stream. */
export function isChandraHtml(raw: string): boolean {
  let from = 0;
  while (from < raw.length) {
    const lt = raw.indexOf("<", from);
    if (lt < 0) return false;
    const isDiv = raw.slice(lt, lt + 4).toLowerCase() === "<div"
      && (raw[lt + 4] === undefined || /[\s>/]/.test(raw[lt + 4]));
    if (!isDiv) {
      from = lt + 1;
      continue;
    }
    const gt = findTagEnd(raw, lt);
    if (gt < 0) {
      // A stream truncated before the closing ">" can still be a Chandra
      // block: classify it as such so the raw HTML never leaks as a preview.
      const windowEnd = Math.min(raw.length, lt + MAX_TAG_LENGTH + 1);
      if (/\bdata-bbox\b/i.test(raw.slice(lt, windowEnd))) return true;
      // A malformed leading tag must not hide a later valid block.
      if (windowEnd >= raw.length) return false;
      from = windowEnd;
      continue;
    }
    if (/\bdata-bbox\b/i.test(raw.slice(lt, gt + 1))) return true;
    from = gt + 1;
  }
  return false;
}

function joinPreviewTexts(texts: readonly string[]): string {
  return texts.map(normalizePreviewText).filter(Boolean).join(" ");
}

function truncatePreview(text: string, maxLength: number): string {
  if (!Number.isFinite(maxLength) || maxLength <= 0) return "";
  if (text.length <= maxLength) return text;
  let end = Math.floor(maxLength);
  // Never cut a surrogate pair in half (emoji, rare symbols).
  const last = text.charCodeAt(end - 1);
  if (last >= 0xd800 && last <= 0xdbff) end -= 1;
  return text.slice(0, end);
}

/** Short, readable history preview — never raw HTML or coordinates. Pure and
 *  identical on the server and in the browser, so the hydrated label matches
 *  the server-rendered one. */
export function ocrPreviewText(
  raw: string,
  maxLength: number = OCR_PREVIEW_MAX_LENGTH,
): string {
  if (!raw) return "";
  const texts = isChandraHtml(raw)
    ? extractChandraBlockTexts(raw)
    : extractUnlimitedOcrTexts(raw);
  return truncatePreview(joinPreviewTexts(texts), maxLength);
}
