// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import { useEffect, useState } from "react";
import type { CarBlock, ContentPreview, ContentSummary, MediaKind } from "@/lib/content-type";
import { formatAddress, formatBytes } from "@/utils/format";

const BOX = "max-h-64 overflow-auto rounded-md bg-secondary/50 p-2 font-mono text-xs";
const FRAME = "max-h-64 max-w-full rounded-md border";
const BLOCK_TEXT_CHARS = 80;

/** Image, player or PDF viewer for `src`; an image or player that fails to load doesn't render anything. */
export function MediaView({ media, src, title }: { media: MediaKind; src: string; title: string }) {
  const [errorSrc, setErrorSrc] = useState<string>();
  if (errorSrc === src) return null;

  const onError = () => setErrorSrc(src);
  switch (media) {
    case "image":
      return <img src={src} alt={title} loading="lazy" onError={onError} className={FRAME} />;
    case "video":
      return <video src={src} controls muted preload="metadata" onError={onError} className={FRAME} />;
    case "audio":
      return <audio src={src} controls preload="metadata" onError={onError} className="w-full max-w-md" />;
    case "pdf":
      return <iframe src={src} title={title} className="h-80 w-full rounded-md border" />;
  }
}

export function ContentView({ preview, title }: { preview: ContentPreview; title: string }) {
  const url = useMediaUrl(preview.kind === "media" ? preview.blob : undefined);
  switch (preview.kind) {
    case "media":
      return url ? <MediaView media={preview.media} src={url} title={title} /> : null;
    case "text":
      return <pre className={`${BOX} whitespace-pre-wrap break-all`}>{preview.text}</pre>;
    case "listing":
      return (
        <ul className={BOX}>
          {preview.entries.map((entry, index) => (
            <li key={index} className="truncate" title={entry}>
              {entry}
            </li>
          ))}
          <MoreEntries shown={preview.entries.length} total={preview.total} />
        </ul>
      );
    case "car":
      return <CarContents roots={preview.roots} blocks={preview.blocks} total={preview.total} />;
    case "manifest":
      return null;
  }
}

function CarContents({ roots, blocks, total }: { roots: string[]; blocks: CarBlock[]; total: number }) {
  const media = blocks.filter((block) => block.content.preview?.kind === "media");
  return (
    <div className="space-y-2">
      {roots.length > 0 && <p className="break-all font-mono text-xs text-muted-foreground">root {roots.join(", ")}</p>}
      <ul className={BOX}>
        {blocks.map(({ cid, size, content }, index) => (
          <li key={index} className="break-words" title={cid}>
            <span className="text-muted-foreground">{formatAddress(cid, 6)}</span> {content.label} · {formatBytes(size)}
            {blockDetail(content)}
          </li>
        ))}
        <MoreEntries shown={blocks.length} total={total} />
      </ul>
      {media.length > 0 && (
        <div className="flex flex-wrap items-start gap-2">
          {media.map(({ content }, index) => (
            <div key={index} className="w-32">
              <ContentView preview={content.preview!} title={content.label} />
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

/** One-line summary of a block inside a CAR: what a directory contains, how a file is split, how text starts. */
function blockDetail({ mime, preview }: ContentSummary): string {
  switch (preview?.kind) {
    case "listing":
      return `: ${preview.entries.join(", ")}`;
    case "manifest":
      return ` · file of ${formatBytes(preview.fileSize)} in ${preview.chunks.length} chunks`;
    case "text":
      // Without a format the text is a hex dump, which isn't useful in a block list.
      return mime ? `: ${preview.text.replace(/\s+/g, " ").slice(0, BLOCK_TEXT_CHARS)}` : "";
    default:
      return "";
  }
}

function MoreEntries({ shown, total }: { shown: number; total: number }) {
  return total > shown ? <li className="text-muted-foreground">and {total - shown} more</li> : null;
}

/**
 * A URL for `blob`. SVG gets a `data:` URL: a blob URL has the console's origin, so an SVG opened
 * from it in its own tab would run its scripts as the console.
 */
function useMediaUrl(blob: Blob | undefined): string | undefined {
  const [url, setUrl] = useState<string>();
  useEffect(() => {
    if (!blob) return;
    if (blob.type === "image/svg+xml") {
      let current = true;
      void blob.text().then((svg) => {
        if (current) setUrl(`data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`);
      });
      return () => {
        current = false;
        setUrl(undefined);
      };
    }
    const objectUrl = URL.createObjectURL(blob);
    setUrl(objectUrl);
    return () => {
      URL.revokeObjectURL(objectUrl);
      setUrl(undefined);
    };
  }, [blob]);
  return url;
}
