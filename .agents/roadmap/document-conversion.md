# document-conversion

Scope: Open work and measured numbers for PDF and picture to Markdown conversion (`sven document`, `document_convert`), and reading documents through the sven service's models.

The behaviour is described in `docs/guides/document-conversion.md`; this ledger
holds what is measured and what is not done.

## Measured

First round (2026-10-26): sven debug build with the PDF dependencies
optimised, on a shared 144-core node; brain served DeepSeek-OCR v1 on one
GH200, one request at a time, so those numbers were server-bound.

| Workload | Result |
|----------|--------|
| RM0090 (1,741 pages, born digital), `--ocr never` | 17 s, about 6,100 pages/min, text extraction on one thread; 72 MB peak at 20 pages |
| RM0090 text-layer quality | 225 of 1,741 pages (13%) judged unreliable (figure labels, bit-field diagrams) and routed to OCR in `auto` |
| DeepSeek-OCR paper, 22 pages, `--ocr always`, v1 serial | 476 s, 0 warnings, CER 0.19 against the PDF's own text (includes Markdown markup and figures) |
| Wonder Stories 1934, pages 49-50 (good archive.org layer) | native vs OCR CER 0.024-0.026: `auto` keeps the layer |
| Wonder Stories 1934, cover and an advert (poor layer) | 20 and 2,395 native characters against 89 and 6,412 recognised: `auto` routes them to OCR |
| NACA 1940s typewritten, pages 4-5 | native vs OCR CER 0.11 and 0.21 (OCR writes equations as LaTeX) |
| getomni rows 1-4 (photos, tables, delivery note) | CER 0.15, 0.73, 0.24, 0.22 against the Markdown ground truth |
| RM0090 pages 100 and 106, v1 OCR vs text layer | OCR recovers the bit-field tables as Markdown tables but misread digits (`D1011` for `01011`); the layer has the digits right and loses the structure |
| Page render | 0.9 s median per page at 150 dpi including PNG encoding |

Second round (2026-10-27): brain main from 02:29 serving DeepSeek-OCR v1 and v2
on gpu0 (shared with a 41 GB peer process), DeepSeek-OCR-2 by the loose name
"deepseek ocr v2", concurrency 16.

| Workload | Before | After |
|----------|--------|-------|
| 1960 newspaper page 1, v2, layout | 57-60 requests, 330 s (serial brain), 89 s on the faster brain | 16 requests, 61 s |
| Same, 4 pages, `auto` | about 60 requests per page | 67 requests (16, 17, 21, 13 per page), 91-93 s wall, peak 16 in flight, backend idle 1 s, 0 warnings, 425 MB client peak |
| RM0090 pages 100-119, `auto` | 17 native, 3 OCR, 46 requests, 188 s | 17 native, 3 OCR, 8 requests, 74 s |
| RM0090 pages 100-119, `--ocr always` | 107 requests (layout fired on every table page), 222 s | 23 requests, 149 s = 8.0 pages/min (register tables are 3,000+ tokens a page, about 400 tokens/s here; the 190-205 pages/min of the server benchmark is for 1,000-token pages on an idle card) |
| `max_tiles` on three pages of the DeepSeek paper (v2) | default (6 tiles): CER 0.158, 0.006 and a loop to the token limit on a figure page | `max_tiles: 0`: 0.158, 0.040, 193 tokens; 60% of the time. The default stays; `0` is the workaround for a page that loops |

Agent level (27B `unsloth/Qwen3.8-27B-GGUF` on gpu0 as the chat model): with an OCR
endpoint that answers every page with HTTP 400, the 27B called `document_convert`
once, reported the server's cause ("too large for that device's budget") and
asked how to proceed, running no other tool; before the instruction it had tried
`pip install pypdf`. The 27B and the OCR server did not fit on the node at
once (a 41 GB and a 56 GB peer process hold the rest of the two cards), so the
literal "convert ... using deepseek ocr v2" was not re-run end to end here; its
parts were run separately (the 27B finding the tool and calling it in the
earlier round, the newspaper and RM0090 numbers above through the CLI).

What cut the requests: the model's multi-box blocks (a paragraph that continues
in the next column) are separate regions instead of one box spanning both
columns, which had defeated every merge; runs of body blocks in one column are
one crop; headlines and one-line blocks keep the layout pass's text; a page
whose blocks do not line up in three disjoint columns (indents and table cells
are not columns) is read whole; and the cheap pre-check also needs the dense ink
of newspaper print (0.13-0.23 measured against 0.03-0.08 for register and
figure pages).

The OpenRouter path was checked against a stub on the OpenRouter driver (no key
is configured here): the request is a `chat/completions` call whose user
message is `[{type: image_url, image_url: {url: data:image/png;base64,...}},
{type: text, text: ...}]`, with the OpenRouter headers.

## Open

- DeepSeek-OCR-2 is not served yet; the default model selection prefers it and
  falls back to any OCR model a provider reports.
- The text extractor runs on one thread; very large born-digital documents
  would gain from splitting it by page range.
- Born-digital pages that carry tables are taken as plain text in `auto`; there
  is no table-structure detection on the text layer, only the quality check.
- `auto` layout is decided by a gutter count and ink density on the rendered
  page, then confirmed by the columns the model finds; a figure page that
  passes the pre-check costs one extra grounding request. A faint scan (the
  Polish newspaper's multi-column page has ink 0.053) misses the pre-check and
  is caught only when its whole-page reading fails.
- Reading order is one deterministic rule (bands, columns, headline-owned
  articles); articles that wrap around a picture or a sidebar are not modelled.
- Handwriting (19th-century German, IAM) was not scored: the available OCR
  model is not a handwriting model.
- **Several pages per request has no measured model yet.** `pages_per_request`
  is off by default; record, per model, CER and cost per page read alone and
  in batches of 2 and 4 on the same pages before recommending a batch size
  anywhere (configuration examples, a hosted default).
- **Isolated workers are not measured.** The worker's memory limit (1 GiB,
  less where the host has less) and the per-request deadlines are chosen, not
  measured: record peak memory and render time per page of a large scanned
  document through `ocr.isolate`, and the cost of a worker's start, before
  tuning them.
- **Very large documents** rewrite one growing manifest after every page; a
  job of thousands of pages wants chunk checkpoints (a page range per file,
  assembled in page order at the end) so a resumed or remote run neither
  rewrites nor re-reads what is done.
- **Fields with where they were read.** "Extract every field as JSON" goes
  through the chat model today (`run_model` with `keep_as: json` and a
  schema, page by page); a converter mode that keeps each value's page and
  the text it came from, and reuses an earlier OCR run instead of paying for
  it again, is not built.
- **PDF pages as attachments** (a record of an earlier attempt is on the
  remote branch `wip/sven-pdf-pages-2026-11-27`; it read PDFs in process and
  is not to be rebased): open the PDF through the worker-backed backend, never
  in process; add a `page_size` op to `DocumentSource` and the worker
  protocol, with `render_fitted` choosing the dpi for a pixel budget; carry
  `region` (fractions of the page) and the per-page text layer into
  `read_file`, `attach_file` and `--attach`; config `tools.pdf.page_px`
  (1..=6000) and `max_pages`, with pages beyond the cap named, not dropped.
  Acceptance: a PDF attached to a vision model arrives as page images plus
  text layers; an encrypted or malformed PDF is an error naming the file.
- Multi-frame TIFF scans are refused (`PictureBackend` reads one frame);
  reading every frame as a page is the next source format.
- **Live runs, 2026-11-11** (`sven document convert` against `brain serve` on
  one Tesla P40, MiniCPM-V as `brain/minicpmv`): a receipt as PNG, as a
  rotated 80%-quality JPEG and as an image-only scanned PDF each became a
  Markdown table with every amount and the total right (7.8 s and 8.3 s a
  page once the model was resident; the first, cold, 179 s); the shop name
  and receipt number at the top were left out by the model. DeepSeek-VL-7B
  declined the page ("I'm sorry ..."), which is now a failed page and not
  its text. Not yet run against OpenRouter: the key on hand had expired.

