// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import * as dagCbor from "@ipld/dag-cbor";
import * as dagJson from "@ipld/dag-json";
import { decode as decodeDagPb } from "@ipld/dag-pb";
import { CidCodec } from "@parity/bulletin-sdk";
import { fileTypeFromBuffer, type FileTypeResult } from "file-type";
import { UnixFS } from "ipfs-unixfs";
import { CID, varint } from "multiformats";
import { isKnownCodec, isKnownHash } from "@/lib/cid-labels";

export type MediaKind = "image" | "video" | "audio" | "pdf";

export interface CarBlock {
  cid: string;
  size: number;
  content: ContentSummary;
}

export type ContentPreview =
  | { kind: "media"; media: MediaKind; blob: Blob }
  | { kind: "text"; text: string }
  | { kind: "listing"; entries: string[]; total: number }
  /** UnixFS file root: CIDs of the chunks it links to, in file order. */
  | { kind: "manifest"; chunks: string[]; fileSize: number }
  /** Blocks of a CAR archive, or of a CAR segment when the upload is one chunk of a larger CAR. */
  | { kind: "car"; roots: string[]; blocks: CarBlock[]; total: number };

export interface ContentSummary {
  label: string;
  mime?: string;
  preview?: ContentPreview;
}

const TEXT_SAMPLE_BYTES = 4096;
const PREVIEW_CHARS = 2000;
const JSON_PARSE_LIMIT = 1024 * 1024;
const LISTING_ENTRY_LIMIT = 50;
const GUNZIP_LIMIT = 8 * 1024 * 1024;
const HEX_PREVIEW_BYTES = 32;

const ARCHIVE_MIMES: Record<string, true> = {
  "application/zip": true,
  "application/x-tar": true,
  "application/gzip": true,
  "application/x-7z-compressed": true,
  "application/x-rar-compressed": true,
  "application/x-bzip2": true,
  "application/x-xz": true,
  "application/zstd": true,
  "application/x-lzip": true,
  "application/x-compress": true,
  "application/x-cpio": true,
  "application/x-unix-archive": true,
  "application/x-lzh-compressed": true,
};

// The first match wins. `markup` is the text after its XML declaration and leading comments.
const TEXT_FORMATS: { label: string; mime: string; matches: (text: string, markup: string) => boolean }[] = [
  { label: "SVG image", mime: "image/svg+xml", matches: (_, markup) => /^(<!doctype svg[^>]*>\s*)?<svg[\s>]/i.test(markup) },
  {
    label: "HTML document",
    mime: "text/html",
    matches: (_, markup) => /^(<!doctype html|<html[\s>]|<head[\s>]|<body[\s>])/i.test(markup),
  },
  { label: "XML document", mime: "application/xml", matches: (text) => text.startsWith("<?xml") },
  // A bracket followed by something only JSON allows there, so INI sections and `[INFO]` logs don't match.
  { label: "JSON", mime: "application/json", matches: (text) => /^(\{\s*["}]|\[\s*([-\d"[{\]]|(true|false|null)\b))/.test(text) },
  { label: "Script", mime: "text/plain", matches: (text) => text.startsWith("#!") },
  { label: "Markdown", mime: "text/markdown", matches: (text) => /^#{1,6} \S/.test(text) },
];

const CARV2_PRAGMA = [0x0a, 0xa1, 0x67, 0x76, 0x65, 0x72, 0x73, 0x69, 0x6f, 0x6e, 0x02];

/** What `data`, stored under a CID with `codec`, contains and the most direct way to show it. */
export function describeContent(data: Uint8Array, codec: number): Promise<ContentSummary> {
  return describe(data, codec, true);
}

/** Bytes in the media previews of `content`, including images inside a CAR. */
export function mediaBytes(content: ContentSummary | undefined): number {
  const preview = content?.preview;
  if (preview?.kind === "media") return preview.blob.size;
  if (preview?.kind === "car") return preview.blocks.reduce((sum, block) => sum + mediaBytes(block.content), 0);
  return 0;
}

/** `content` with its media previews dropped, so their bytes can be released. */
export function withoutMedia(content: ContentSummary | undefined): ContentSummary | undefined {
  const preview = content?.preview;
  if (!content || mediaBytes(content) === 0) return content;
  if (preview?.kind === "car") {
    const blocks = preview.blocks.map((block) => ({ ...block, content: withoutMedia(block.content)! }));
    return { ...content, preview: { ...preview, blocks } };
  }
  return { label: content.label, mime: content.mime };
}

/** `unpack`: look inside gzip and CAR containers; off for content already found inside one. */
async function describe(data: Uint8Array, codec: number, unpack: boolean): Promise<ContentSummary> {
  if (codec === CidCodec.DagPb) return describeDagPb(data, unpack);
  if (codec === CidCodec.DagCbor) return describeDagCbor(data);
  return describeBytes(data, unpack);
}

async function describeBytes(data: Uint8Array, unpack: boolean): Promise<ContentSummary> {
  const car = unpack ? await describeCar(data) : undefined;
  if (car) return car;
  const fileType = await fileTypeFromBuffer(data);
  // file-type also recognizes some text formats: SVG comes back as XML, which the text path labels better,
  // while calendars, contacts and subtitles get file-type's label with the text preview.
  const textual = !fileType || fileType.mime === "application/xml" || fileType.mime.startsWith("text/");
  const text = textual ? describeText(data) : undefined;
  if (text && fileType?.mime.startsWith("text/")) {
    return { ...text, label: fileTypeLabel(fileType), mime: fileType.mime };
  }
  if (text) return text;
  if (fileType) return describeFileType(data, fileType, unpack);
  return {
    label: looksRandom(data) ? "Encrypted or random data" : "Binary",
    preview: {
      kind: "text",
      text: Array.from(data.subarray(0, HEX_PREVIEW_BYTES), (byte) => byte.toString(16).padStart(2, "0")).join(" "),
    },
  };
}

/**
 * Whether the byte values are spread as evenly as in random data, which is what encryption produces:
 * a chi-square statistic over the 256 values below what any structured format produces.
 */
function looksRandom(data: Uint8Array): boolean {
  // Under 5 expected occurrences per byte value the statistic doesn't apply.
  if (data.length < 256 * 5) return false;
  const counts = new Uint32Array(256);
  for (const byte of data) counts[byte] = counts[byte]! + 1;
  const expected = data.length / 256;
  const chiSquare = counts.reduce((sum, count) => sum + (count - expected) ** 2 / expected, 0);
  // Uniform bytes average 255 (255 degrees of freedom, standard deviation about 22.6).
  return chiSquare < 350;
}

async function describeFileType(
  data: Uint8Array,
  fileType: FileTypeResult,
  unpack: boolean,
): Promise<ContentSummary> {
  const { mime } = fileType;
  const label = fileTypeLabel(fileType);
  const media = mime === "application/pdf" ? "pdf" : mime.split("/")[0];
  if (media === "image" || media === "video" || media === "audio" || media === "pdf") {
    return { label, mime, preview: { kind: "media", media, blob: toBlob(data, mime) } };
  }
  if (mime === "application/gzip" && unpack) {
    const inner = await gunzip(data);
    if (inner.length > 0) {
      const content = await describeBytes(inner, false);
      return { label: `${content.label} (gzip)`, mime, preview: content.preview };
    }
  }
  const entries = mime === "application/x-tar" ? listTar(data) : isZip(data) ? listZip(data) : [];
  return entries.length > 0 ? { label, mime, preview: listing(entries) } : { label, mime };
}

function fileTypeLabel({ ext, mime }: FileTypeResult): string {
  return `${ext.toUpperCase()} ${fileCategory(mime)}`;
}

function fileCategory(mime: string): string {
  const top = mime.split("/")[0];
  if (top === "image" || top === "video" || top === "audio" || top === "font" || top === "model") return top;
  if (ARCHIVE_MIMES[mime]) return "archive";
  if (/pdf|officedocument|opendocument|epub|rtf|msword|ms-excel|ms-powerpoint/.test(mime)) return "document";
  return "file";
}

function describeText(data: Uint8Array): ContentSummary | undefined {
  let sample: string;
  try {
    // `stream` buffers a multi-byte character cut by the sample end instead of rejecting it.
    sample = new TextDecoder("utf-8", { fatal: true }).decode(data.subarray(0, TEXT_SAMPLE_BYTES), { stream: true });
  } catch {
    return undefined;
  }
  if (/[\x00-\x08\x0e-\x1f\x7f]/.test(sample)) return undefined;

  const start = sample.trimStart();
  const markup = skipXmlPrologue(start);
  const { label, mime } = TEXT_FORMATS.find(({ matches }) => matches(start, markup)) ?? { label: "Text", mime: "text/plain" };
  if (mime === "image/svg+xml") return { label, mime, preview: { kind: "media", media: "image", blob: toBlob(data, mime) } };

  const title = mime === "text/html" ? /<title[^>]*>([^<]*)<\/title>/i.exec(sample)?.[1]?.trim() : undefined;
  const text = (mime === "application/json" && formatJson(data)) || new TextDecoder().decode(data.subarray(0, PREVIEW_CHARS * 4));
  const snippet = text.trim().slice(0, PREVIEW_CHARS);
  return {
    label: title ? `${label} · ${title}` : label,
    mime,
    preview: snippet ? { kind: "text", text: snippet } : undefined,
  };
}

/** `text` from the first part that isn't an XML declaration, processing instruction or comment. */
function skipXmlPrologue(text: string): string {
  let rest = text;
  for (;;) {
    const close = rest.startsWith("<?") ? "?>" : rest.startsWith("<!--") ? "-->" : undefined;
    const end = close ? rest.indexOf(close) : -1;
    if (!close || end < 0) return rest;
    rest = rest.slice(end + close.length).trimStart();
  }
}

function formatJson(data: Uint8Array): string | undefined {
  if (data.length > JSON_PARSE_LIMIT) return undefined;
  try {
    return JSON.stringify(JSON.parse(new TextDecoder().decode(data)), null, 2);
  } catch {
    return undefined;
  }
}

async function describeDagPb(data: Uint8Array, unpack: boolean): Promise<ContentSummary> {
  let node;
  let unixfs;
  try {
    node = decodeDagPb(data);
    unixfs = node.Data ? UnixFS.unmarshal(node.Data) : undefined;
  } catch {
    return { label: "DAG-PB (invalid)" };
  }
  if (unixfs?.type === "file" || unixfs?.type === "raw") {
    if (node.Links.length === 0) return describeBytes(unixfs.data ?? new Uint8Array(), unpack);
    const chunks = node.Links.map((link) => link.Hash.toString());
    return { label: "File", preview: { kind: "manifest", chunks, fileSize: Number(unixfs.fileSize()) } };
  }
  if (unixfs?.type === "directory" || unixfs?.type === "hamt-sharded-directory") {
    return { label: "Directory", preview: listing(node.Links.map((link) => link.Name ?? link.Hash.toString())) };
  }
  if (unixfs?.type === "symlink") {
    return { label: "Symlink", preview: { kind: "text", text: new TextDecoder().decode(unixfs.data) } };
  }
  return {
    label: unixfs ? `UnixFS ${unixfs.type}` : "DAG-PB node",
    preview: node.Links.length > 0 ? listing(node.Links.map((link) => link.Hash.toString())) : undefined,
  };
}

function describeDagCbor(data: Uint8Array): ContentSummary {
  let json: Uint8Array;
  try {
    // DAG-JSON spells out CIDs and bytes, which plain JSON can't represent.
    json = dagJson.encode(dagCbor.decode(data));
  } catch {
    return { label: "DAG-CBOR (invalid)" };
  }
  const text = formatJson(json)?.slice(0, PREVIEW_CHARS);
  return { label: "DAG-CBOR", mime: "application/vnd.ipld.dag-cbor", preview: text ? { kind: "text", text } : undefined };
}

/** A CAR archive, or a run of CAR sections cut from one; undefined unless `data` starts with either. */
async function describeCar(data: Uint8Array): Promise<ContentSummary | undefined> {
  let car = data;
  if (car.length >= 51 && CARV2_PRAGMA.every((byte, index) => car[index] === byte)) {
    // CARv2 wraps a CARv1 payload whose offset and size follow the 16-byte characteristics field.
    const view = new DataView(car.buffer, car.byteOffset, car.byteLength);
    const offset = Number(view.getBigUint64(27, true));
    car = car.subarray(offset, offset + Number(view.getBigUint64(35, true)));
  }

  const header = readCarHeader(car);
  const blocks: CarBlock[] = [];
  let total = 0;
  for (let section = readCarSection(car, header?.end ?? 0); section; section = readCarSection(car, section.end)) {
    total += 1;
    if (blocks.length < LISTING_ENTRY_LIMIT) {
      const content = await describe(section.block, section.cid.code, false);
      blocks.push({ cid: section.cid.toString(), size: section.block.length, content });
    }
  }
  if (!header && total === 0) return undefined;
  return {
    label: header ? "CAR archive" : "CAR segment",
    mime: "application/vnd.ipld.car",
    preview: { kind: "car", roots: header?.roots ?? [], blocks, total },
  };
}

function readCarHeader(data: Uint8Array): { roots: string[]; end: number } | undefined {
  try {
    const [length, lengthBytes] = varint.decode(data);
    const header = dagCbor.decode<{ version?: unknown; roots?: unknown }>(data.subarray(lengthBytes, lengthBytes + length));
    if (header.version !== 1 || !Array.isArray(header.roots)) return undefined;
    return { roots: header.roots.map(String), end: lengthBytes + length };
  } catch {
    return undefined;
  }
}

/**
 * The section at `offset`; undefined at the end of the data or when the bytes there aren't a whole
 * section. A section must open with a CID of a kind Bulletin stores, so arbitrary binaries don't match.
 */
function readCarSection(data: Uint8Array, offset: number): { cid: CID; block: Uint8Array; end: number } | undefined {
  if (offset >= data.length) return undefined;
  try {
    const [length, lengthBytes] = varint.decode(data, offset);
    const end = offset + lengthBytes + length;
    if (length === 0 || end > data.length) return undefined;
    const [cid, block] = CID.decodeFirst(data.subarray(offset + lengthBytes, end));
    if (!isKnownCodec(cid.code) || !isKnownHash(cid.multihash.code) || cid.multihash.size !== 32) return undefined;
    return { cid, block, end };
  } catch {
    return undefined;
  }
}

function listing(entries: string[]): ContentPreview {
  return { kind: "listing", entries: entries.slice(0, LISTING_ENTRY_LIMIT), total: entries.length };
}

function toBlob(data: Uint8Array, type: string): Blob {
  // Decoded call arguments own a plain `ArrayBuffer`; the cast only narrows the type.
  return new Blob([data as Uint8Array<ArrayBuffer>], { type });
}

/** Decompressed bytes, stopping once past `GUNZIP_LIMIT`; a truncated stream yields what it decompressed. */
async function gunzip(data: Uint8Array): Promise<Uint8Array> {
  const reader = toBlob(data, "application/gzip").stream().pipeThrough(new DecompressionStream("gzip")).getReader();
  const chunks: Uint8Array<ArrayBuffer>[] = [];
  let size = 0;
  try {
    for (let result = await reader.read(); !result.done; result = await reader.read()) {
      chunks.push(result.value);
      size += result.value.length;
      if (size >= GUNZIP_LIMIT) {
        await reader.cancel();
        break;
      }
    }
  } catch {
    // The first chunk of a larger upload ends mid-stream; its prefix is still worth describing.
  }
  return new Uint8Array(await new Blob(chunks).arrayBuffer());
}

function isZip(data: Uint8Array): boolean {
  return data[0] === 0x50 && data[1] === 0x4b && data[2] === 0x03 && data[3] === 0x04;
}

/**
 * Entry paths from the central directory or, when the archive is cut short (the first chunk of a larger
 * upload), from the local headers up to the first entry whose compressed size isn't stated up front.
 */
function listZip(data: Uint8Array): string[] {
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const decoder = new TextDecoder();
  const paths: string[] = [];
  // The end-of-central-directory record is 22 bytes plus a comment of up to 64 KiB.
  for (let end = data.length - 22; end >= Math.max(0, data.length - 22 - 0xffff); end--) {
    if (view.getUint32(end, true) !== 0x06054b50) continue;
    let offset = view.getUint32(end + 16, true);
    for (let remainingEntries = view.getUint16(end + 10, true); remainingEntries > 0 && offset + 46 <= data.length; remainingEntries--) {
      if (view.getUint32(offset, true) !== 0x02014b50) break;
      const nameLength = view.getUint16(offset + 28, true);
      paths.push(decoder.decode(data.subarray(offset + 46, offset + 46 + nameLength)));
      offset += 46 + nameLength + view.getUint16(offset + 30, true) + view.getUint16(offset + 32, true);
    }
    return paths;
  }
  for (let offset = 0; offset + 30 <= data.length && view.getUint32(offset, true) === 0x04034b50; ) {
    const nameLength = view.getUint16(offset + 26, true);
    paths.push(decoder.decode(data.subarray(offset + 30, offset + 30 + nameLength)));
    // Flag bit 3: the sizes follow the data in a descriptor, so the next header can't be located.
    if (view.getUint16(offset + 6, true) & 0x08) break;
    offset += 30 + nameLength + view.getUint16(offset + 28, true) + view.getUint32(offset + 18, true);
  }
  return paths;
}

function listTar(data: Uint8Array): string[] {
  const decoder = new TextDecoder();
  const paths: string[] = [];
  for (let offset = 0; offset + 512 <= data.length && data[offset] !== 0; ) {
    const header = data.subarray(offset, offset + 512);
    const field = (start: number, length: number) =>
      decoder.decode(header.subarray(start, start + length)).replace(/\0[\s\S]*$/, "");
    // `x` and `g` are PAX extended headers, not entries.
    const type = String.fromCharCode(header[156]!);
    if (type !== "x" && type !== "g") {
      const prefix = field(345, 155);
      paths.push(prefix ? `${prefix}/${field(0, 100)}` : field(0, 100));
    }
    // A negative or unreadable size counts as empty, so every header moves the offset forward.
    const size = parseInt(field(124, 12).trim(), 8);
    offset += 512 + Math.ceil((size > 0 ? size : 0) / 512) * 512;
  }
  return paths;
}
