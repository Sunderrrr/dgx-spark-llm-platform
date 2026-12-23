/* Unit tests for the DOM-free OCR history preview (lib/ocr-preview.ts).
 *
 * The history label is rendered on the server and again during hydration: the
 * preview must therefore be a pure string transformation, identical without a
 * DOMParser/window. The first fixture is the real shape stored by the portal
 * for a chandra OCR job (`GET /api/ocr/history`, read-only): one top-level
 * `<div data-bbox …>` wrapping a paragraph.
 *
 * Runs with the package's `npm test` (`node --test tests/*.test.ts`). */

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import {
  OCR_PREVIEW_MAX_LENGTH,
  decodeHtmlEntities,
  extractChandraBlockTexts,
  extractUnlimitedOcrTexts,
  isChandraHtml,
  ocrPreviewText,
} from "../lib/ocr-preview.ts";

const REAL_HISTORY_ENTRY =
  '<div data-bbox="37 375 857 440" data-label="Text"><p>Facture 2026-117 : total 482,50 EUR</p></div>';

test("a real chandra history entry previews its text, never the HTML or bbox", () => {
  assert.equal(ocrPreviewText(REAL_HISTORY_ENTRY), "Facture 2026-117 : total 482,50 EUR");
  assert.equal(OCR_PREVIEW_MAX_LENGTH, 80);
});

test("several data-bbox blocks are extracted in order, whatever the attribute order", () => {
  const html = [
    '<div data-bbox="0 0 500 100" data-label="Page-Header"><h1>Annual report</h1></div>',
    '<div data-label="Text" data-bbox="0 120 500 300"><p>First paragraph</p><p>Second line</p></div>',
  ].join("\n");
  assert.deepEqual(extractChandraBlockTexts(html), [
    "Annual report",
    "First paragraph Second line",
  ]);
  assert.equal(ocrPreviewText(html), "Annual report First paragraph Second line");
});

test("HTML entities, accents and non-breaking spaces are decoded and normalised", () => {
  const html =
    '<div data-bbox="1 2 3 4"><p>L&rsquo;&eacute;t&eacute; &amp; l&rsquo;automne&nbsp;: '
    + '12&nbsp;&euro; &mdash; &quot;ok&quot; &#233; &#x20AC;</p></div>';
  assert.equal(ocrPreviewText(html), 'L’été & l’automne : 12 € — "ok" é €');
  assert.equal(decodeHtmlEntities("&amp;lt; &unknown; &#x1F600;"), "&lt; &unknown; 😀");
  // Uppercase hex references are valid HTML5; inherited prototype names are
  // not entities and must stay literal.
  assert.equal(decodeHtmlEntities("&#X20AC; &toString; &constructor;"), "€ &toString; &constructor;");
});

test("malformed or truncated OCR output stays linear and previewable", () => {
  const started = Date.now();
  // No closing ">" anywhere: the parser must stop instead of rescanning the
  // tail on every "<" (the original quadratic case, ~216 ms for 32 KB).
  const noClose = '<div data-bbox="1 2 3 4">' + "x<y ".repeat(8000);
  assert.ok(ocrPreviewText(noClose).startsWith("x<y"));
  // A huge unfinished tag must not be scanned to the end either.
  const hugeTag = '<div data-bbox="1 2 3 4"><a ' + "b ".repeat(16000);
  const hugePreview = ocrPreviewText(hugeTag);
  assert.ok(hugePreview.startsWith("<a"));
  assert.ok(hugePreview.length <= 80);
  // Plain text that merely mentions the attribute is not Chandra HTML.
  assert.equal(
    ocrPreviewText("Text [1, 2, 3, 4]the data-bbox= attribute"),
    "the data-bbox= attribute",
  );
  assert.ok(Date.now() - started < 500, "malformed preview should not scan quadratically");
});

test("Chandra detection handles quoted '>' and stays linear on malformed streams", () => {
  // A ">" inside an earlier quoted attribute must not hide data-bbox.
  const quoted = '<div data-label="a > b" data-bbox="1 2 3 4"><p>Texte</p></div>';
  assert.equal(isChandraHtml(quoted), true);
  assert.equal(ocrPreviewText(quoted), "Texte");
  // Repeated "<div" without any ">" must not scan the tail for every start.
  const floods = `${"x".repeat(200)}${"<div".repeat(8000)}`;
  const started = Date.now();
  assert.equal(isChandraHtml(floods), false);
  assert.ok(Date.now() - started < 250, "detection must stay linear on malformed input");
  // Quoted ">" inside repeated tags must not defeat the tag guard either.
  const tricky = '<div data-bbox="1 2 3 4">' + '<a ">">'.repeat(4000);
  assert.equal(ocrPreviewText(tricky), "");
  assert.ok(Date.now() - started < 500, "quoted '>' tags must parse linearly");
  // A literal "<" in text followed by an apostrophe must not abort the parse.
  assert.equal(
    ocrPreviewText('<div data-bbox="1 2 3 4"><p>prix < 5 € l\'unité</p></div>'),
    "prix < 5 € l'unité",
  );
  // A malformed leading <div must not hide a later valid block.
  const leading =
    '<div ' + "x".repeat(5000) + '<div data-bbox="1 2 3 4"><p>ok</p></div>';
  assert.equal(isChandraHtml(leading), true);
  assert.equal(ocrPreviewText(leading), "ok");
});

test("inline formatting stays glued together; block tags and <br> separate words", () => {
  assert.equal(ocrPreviewText('<div data-bbox="1 2 3 4"><b>Fact</b>ure</div>'), "Facture");
  assert.equal(
    ocrPreviewText('<div data-bbox="1 2 3 4">Line one<br>Line two</div>'),
    "Line one Line two",
  );
  assert.equal(
    ocrPreviewText(
      '<div data-bbox="1 2 3 4"><table><tr><td>A</td><td>B</td></tr></table></div>',
    ),
    "A B",
  );
});

test("plain text without HTML is kept, lines joined with one space", () => {
  assert.equal(
    ocrPreviewText("Facture 2026-117 : total 482,50 EUR"),
    "Facture 2026-117 : total 482,50 EUR",
  );
  assert.equal(ocrPreviewText("Line one\nLine two"), "Line one Line two");
  assert.deepEqual(extractUnlimitedOcrTexts("Line one\r\nLine two"), ["Line one", "Line two"]);
});

test("Unlimited-OCR lines drop their coordinates and keep text-only fallbacks", () => {
  const raw = [
    "Text [10, 20, 300, 400]First line",
    "Text [10, 420, 300, 500]Second line",
    "plain fallback without coordinates",
  ].join("\n");
  assert.deepEqual(extractUnlimitedOcrTexts(raw), [
    "First line",
    "Second line",
    "plain fallback without coordinates",
  ]);
  assert.equal(
    ocrPreviewText(raw),
    "First line Second line plain fallback without coordinates",
  );
});

test("empty and whitespace-only inputs preview as an empty string", () => {
  assert.equal(ocrPreviewText(""), "");
  assert.equal(ocrPreviewText("   \n\t  "), "");
  assert.deepEqual(extractChandraBlockTexts(""), []);
  assert.deepEqual(extractUnlimitedOcrTexts(""), []);
});

test("long text is truncated to 80 characters", () => {
  const longText = "A".repeat(120);
  const preview = ocrPreviewText(longText);
  assert.equal(preview.length, 80);
  assert.equal(preview, "A".repeat(80));

  const longHtml = `<div data-bbox="0 0 1 1"><p>${"word ".repeat(40)}</p></div>`;
  const htmlPreview = ocrPreviewText(longHtml);
  assert.equal(htmlPreview.length, 80);
  assert.equal(htmlPreview, "word ".repeat(40).trim().slice(0, 80));

  // A custom limit is honoured and a surrogate pair is never split.
  assert.equal(ocrPreviewText("abcdefghij", 4), "abcd");
  const emoji = ocrPreviewText("a😀b", 2);
  assert.equal(emoji.length, 1);
  assert.equal(emoji, "a");
});

test("malformed HTML: unclosed tags, stray closers and comments do not throw or leak markup", () => {
  // Unclosed block and paragraph at end of stream.
  assert.equal(ocrPreviewText('<div data-bbox="1 2 3 4"><p>Facture 2026-117'), "Facture 2026-117");
  // Unclosed <p> closed by the parent's </div>.
  assert.equal(ocrPreviewText('<div data-bbox="1 2 3 4"><p>Hello</div>'), "Hello");
  // Stray closer inside the block is ignored, not turned into a space.
  assert.equal(ocrPreviewText('<div data-bbox="1 2 3 4">Hel</p>lo</div>'), "Hello");
  // Unclosed opening tag at EOF: there is no block to read.
  assert.equal(ocrPreviewText('<div data-bbox="1 2 3 4"'), "");
  // Comments are ignored; a "<" that starts no tag stays text.
  assert.equal(
    ocrPreviewText('<div data-bbox="1 2 3 4"><!-- note -->1 < 2 &amp; 3 > 2</div>'),
    "1 < 2 & 3 > 2",
  );
  // Single quotes and a nested data-bbox stay part of the parent block.
  assert.equal(
    ocrPreviewText("<div data-label='Text' data-bbox='1 2 3 4'>Outer <div data-bbox='5 6 7 8'>inner</div> tail</div>"),
    "Outer inner tail",
  );
});

test("the preview runs in Node without DOMParser or window, and the module never uses them", () => {
  const globals = globalThis as { DOMParser?: unknown; window?: unknown; document?: unknown };
  const saved = {
    DOMParser: globals.DOMParser,
    window: globals.window,
    document: globals.document,
  };
  try {
    globals.DOMParser = undefined;
    globals.window = undefined;
    globals.document = undefined;
    assert.equal(ocrPreviewText(REAL_HISTORY_ENTRY), "Facture 2026-117 : total 482,50 EUR");
  } finally {
    for (const key of ["DOMParser", "window", "document"] as const) {
      if (saved[key] === undefined) delete globals[key];
      else globals[key] = saved[key];
    }
  }

  // Static guard: the source must not reference DOM APIs, comments aside.
  const source = readFileSync(join(import.meta.dirname, "..", "lib", "ocr-preview.ts"), "utf8")
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/\/\/.*$/gm, "");
  assert.doesNotMatch(source, /\bDOMParser\b/);
  assert.doesNotMatch(source, /\bwindow\b/);
  assert.doesNotMatch(source, /\bdocument\b/);
});
