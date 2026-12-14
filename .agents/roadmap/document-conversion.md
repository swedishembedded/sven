<!-- SPDX-License-Identifier: CC-BY-4.0 -->
<!-- Copyright (c) 2026 Martin Schröder <info@swedishembedded.com> -->

# document-conversion

Scope: PDF and picture to Markdown conversion (`sven document`, `document_convert`), reading documents through the sven service's models, and PDF pages as attachments.

## Status

Described in `docs/guides/document-conversion.md`: the text layer where it is
reliable, OCR otherwise (`auto`), layout-aware OCR with region merging,
documents read in confined workers, several OCR providers including the sven
service and OpenRouter. Live check on 2026-11-11 against `brain serve` with
MiniCPM-V on one P40: a receipt as PNG, a rotated JPEG and an image-only PDF
each became a correct Markdown table (7.8-8.3 s a page once resident).

## Measured

| Workload | Result |
|----------|--------|
| RM0090 (1,741 pages, born digital), `--ocr never` | 17 s, one thread, 72 MB peak at 20 pages; 225 pages (13%) routed to OCR in `auto` |
| RM0090 pages 100-119, `auto`, DeepSeek-OCR-2 at concurrency 16 | 17 native, 3 OCR, 8 requests, 74 s |
| RM0090 pages 100-119, `--ocr always` | 23 requests, 149 s (8.0 pages/min; register tables are 3,000+ tokens a page) |
| 1960 newspaper page, layout | 16 requests, 61 s (was 57-60 requests) |
| Page render | 0.9 s median at 150 dpi including PNG encoding |
| `max_tiles: 0` on a figure page that loops at the default | 193 tokens instead of the token limit; the default stays |

## Needs a GPU run or hardware

- `pages_per_request` (off by default): CER and cost per page alone and in
  batches of 2 and 4 per model before recommending a batch size.
- Isolated workers: peak memory and render time per page of a large scanned
  document through `ocr.isolate`, and a worker's start cost, before tuning the
  1 GiB limit and deadlines.
- An OpenRouter run (the key on hand had expired; the path is checked against
  a stub).

## Not started (outside this release)

- **PDF pages as attachments.** Open the PDF through the worker-backed
  backend, never in process; add a `page_size` op to `DocumentSource` and the
  worker protocol, with `render_fitted` choosing the dpi for a pixel budget;
  carry `region` (fractions of the page) and the per-page text layer into
  `read_file`, `attach_file` and `--attach`; config `tools.pdf.page_px`
  (1..=6000) and `max_pages`, pages beyond the cap named, not dropped. An
  earlier in-process attempt is a record on the remote branch
  `wip/sven-pdf-pages-2026-11-27`; do not rebase it. Acceptance: a PDF
  attached to a vision model arrives as page images plus text layers; an
  encrypted or malformed PDF is an error naming the file.
- DeepSeek-OCR-2 served by default (selection falls back to any OCR model).
- Parallel text extraction by page range; table-structure detection on the
  text layer; reading order for articles wrapped around pictures; chunk
  checkpoints for jobs of thousands of pages; multi-frame TIFF.
- Field extraction that keeps each value's page and source text and reuses an
  earlier OCR run (C03-005, SVEN-008). The `document-extraction` sample's
  quote gate checks text-layer pages only; a scanned page's quotes need page
  anchors in the Markdown and a manifest a gate can check.
- **Formats beyond PDF and pictures** (C03, register risk R3): DOCX, XLSX,
  PPTX, HTML and EML are refused. Decide whether a converter belongs in a
  package's toolkit (converting to PDF before the run) or here; until then
  the limit is stated where documents are offered.
- Handwriting (no handwriting model is available to score).
