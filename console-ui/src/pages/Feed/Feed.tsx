// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import { useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { ExternalLink, Radio, Users, X } from "lucide-react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/Card";
import { Badge } from "@/components/ui/Badge";
import { Input } from "@/components/ui/Input";
import { Spinner } from "@/components/ui/Spinner";
import { ContentView, MediaView } from "@/components/ContentView";
import { useConnectionStatus, useNetwork } from "@/state/chain.state";
import { MAX_FEED_UPLOADS, useUploadFeed } from "@/state/feed.state";
import { buildIpfsUrl } from "@/lib/ipfs";
import { manifestOf, uploaderAccount, type FeedUpload, type Uploader } from "@/lib/upload-feed";
import { formatAddress, formatBlockNumber, formatBytes } from "@/utils/format";

const TOP_UPLOADERS = 10;

const UPLOADER_LABELS: Record<Uploader["kind"], string> = {
  signed: "Signed",
  hop: "via HOP",
  unsigned: "Unsigned (preimage)",
  undecoded: "Undecoded",
};

interface UploaderTotal {
  key: string;
  uploader: Uploader;
  count: number;
  bytes: number;
}

export function Feed() {
  const connection = useConnectionStatus();
  const network = useNetwork();
  const { uploads, startBlock, gapBlockCount, error, blockFailures } = useUploadFeed();
  const [filter, setFilter] = useState("");

  const query = filter.trim();
  const visibleUploads = query
    ? uploads.filter(
        (upload) =>
          uploaderAccount(upload.uploader)?.includes(query) ||
          upload.cid.includes(query) ||
          manifestOf(upload)?.chunks.some((cid) => cid.includes(query)),
      )
    : uploads;

  const { uploaders, totalBytes } = useMemo(() => {
    const totals = new Map<string, UploaderTotal>();
    let totalBytes = 0;
    for (const upload of uploads) {
      // A manifest stands for the whole file it links, whose chunks the feed folds into it.
      const bytes = manifestOf(upload)?.fileSize ?? upload.size;
      totalBytes += bytes;
      const key = uploaderAccount(upload.uploader) ?? upload.uploader.kind;
      const total = totals.get(key) ?? { key, uploader: upload.uploader, count: 0, bytes: 0 };
      total.count += 1;
      total.bytes += bytes;
      totals.set(key, total);
    }
    const uploaders = [...totals.values()].sort((left, right) => right.bytes - left.bytes).slice(0, TOP_UPLOADERS);
    return { uploaders, totalBytes };
  }, [uploads]);

  const starting = connection === "connected" && !error && startBlock === undefined;
  const status =
    error ??
    (connection !== "connected"
      ? "Not connected"
      : starting
        ? "Starting…"
        : `Watching finalized blocks since ${formatBlockNumber(startBlock)}`);

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-3xl font-bold tracking-tight">Live Feed</h1>
        <p className="text-muted-foreground">
          Data stored on the Bulletin Chain as blocks finalize: who uploaded it and what it is
        </p>
      </div>

      <div className="grid gap-6 lg:grid-cols-3">
        <Card className="lg:col-span-2">
          <CardHeader className="space-y-3 pb-3">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <CardTitle className="flex items-center gap-2 text-lg">
                <Radio className="h-5 w-5" />
                Uploads
              </CardTitle>
              <div className="flex flex-col items-end text-xs">
                <span className={error ? "text-destructive" : "text-muted-foreground"}>{status}</span>
                {gapBlockCount !== undefined && (
                  <span className="text-destructive">{gapBlockCount} blocks skipped while disconnected</span>
                )}
                {blockFailures && (
                  <span className="text-destructive" title={blockFailures.last}>
                    {blockFailures.count} blocks failed to load, last {blockFailures.last}
                  </span>
                )}
              </div>
            </div>
            <div className="relative">
              <Input
                placeholder="Filter by account or CID"
                value={filter}
                onChange={(event) => setFilter(event.target.value)}
                className="pr-9 font-mono text-xs"
              />
              {filter && (
                <button
                  type="button"
                  onClick={() => setFilter("")}
                  className="absolute right-2 top-1/2 -translate-y-1/2 rounded p-1 text-muted-foreground hover:bg-muted hover:text-foreground"
                  title="Clear filter"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              )}
            </div>
          </CardHeader>
          <CardContent>
            {starting ? (
              <div className="flex justify-center py-8">
                <Spinner />
              </div>
            ) : visibleUploads.length === 0 ? (
              <p className="py-8 text-center text-muted-foreground">
                {query ? "No uploads match the filter" : "No uploads yet"}
              </p>
            ) : (
              <div className="space-y-2">
                {visibleUploads.map((upload) => (
                  <UploadEntry
                    key={`${upload.blockNumber}-${upload.index}`}
                    upload={upload}
                    gateway={network.ipfsGateway}
                    onAccountClick={setFilter}
                  />
                ))}
              </div>
            )}
          </CardContent>
        </Card>

        <Card className="self-start">
          <CardHeader className="pb-3">
            <CardTitle className="flex items-center gap-2 text-lg">
              <Users className="h-5 w-5" />
              Top Uploaders
            </CardTitle>
            <CardDescription>
              {uploads.length} uploads · {formatBytes(totalBytes)}
              {uploads.length === MAX_FEED_UPLOADS && ` (latest ${MAX_FEED_UPLOADS})`}
            </CardDescription>
          </CardHeader>
          <CardContent>
            {uploaders.length === 0 ? (
              <p className="py-4 text-center text-sm text-muted-foreground">No uploads yet</p>
            ) : (
              <div className="space-y-1">
                {uploaders.map(({ key, uploader, count, bytes }) => {
                  const account = uploaderAccount(uploader);
                  return (
                    <button
                      key={key}
                      type="button"
                      disabled={!account}
                      onClick={() => account && setFilter(account)}
                      className="flex w-full items-center justify-between gap-2 rounded-md p-2 text-left hover:bg-secondary disabled:hover:bg-transparent"
                      title={account}
                    >
                      <span className={account ? "font-mono text-sm" : "text-sm text-muted-foreground"}>
                        {account ? formatAddress(account) : UPLOADER_LABELS[uploader.kind]}
                      </span>
                      <span className="whitespace-nowrap text-xs text-muted-foreground">
                        {count} · {formatBytes(bytes)}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </CardContent>
        </Card>
      </div>
    </div>
  );
}

function UploadEntry({
  upload,
  gateway,
  onAccountClick,
}: {
  upload: FeedUpload;
  gateway?: string;
  onAccountClick: (account: string) => void;
}) {
  const account = uploaderAccount(upload.uploader);
  const manifest = manifestOf(upload);
  const summary = manifest ? upload.firstChunk : upload.content;
  const preview = summary?.preview;
  const label = manifest
    ? `${summary?.label ?? "File"} · ${formatBytes(manifest.fileSize)} in ${manifest.chunks.length} chunks`
    : summary?.label;
  const title = label ?? upload.cid;
  const gatewayUrl = gateway ? buildIpfsUrl(upload.cid, gateway) : undefined;

  return (
    <div data-testid="feed-upload" className="space-y-2 rounded-md border p-3">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <Badge variant="outline" className="font-mono">
          {formatBlockNumber(upload.blockNumber)}
        </Badge>
        <span className="text-xs text-muted-foreground">{new Date(upload.timestamp).toLocaleTimeString()}</span>
        {account && (
          <button type="button" onClick={() => onAccountClick(account)} className="font-mono hover:underline" title={account}>
            {formatAddress(account)}
          </button>
        )}
        {upload.uploader.kind !== "signed" && <Badge variant="secondary">{UPLOADER_LABELS[upload.uploader.kind]}</Badge>}
        <span className="ml-auto font-mono text-xs text-muted-foreground">{formatBytes(upload.size)}</span>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {label && <Badge>{label}</Badge>}
        {summary?.mime && <span className="font-mono text-xs text-muted-foreground">{summary.mime}</span>}
        <Link
          to={`/download?cid=${upload.cid}`}
          target="_blank"
          rel="noopener noreferrer"
          className="font-mono text-xs text-primary hover:underline"
          title={upload.cid}
        >
          {formatAddress(upload.cid, 12)}
        </Link>
        {gatewayUrl && (
          <a
            href={gatewayUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="inline-flex items-center gap-1 text-xs text-primary hover:underline"
          >
            gateway
            <ExternalLink className="h-3 w-3" />
          </a>
        )}
      </div>
      {/* The gateway serves a chunked file whole; without one, its first chunk shows how it starts. */}
      {manifest && gatewayUrl && preview?.kind === "media" ? (
        <MediaView media={preview.media} src={gatewayUrl} title={title} />
      ) : (
        preview && <ContentView preview={preview} title={title} />
      )}
    </div>
  );
}
