// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import { bind } from "@react-rxjs/core";
import { CID } from "multiformats/cid";
import type { BlockInfo, PolkadotClient } from "polkadot-api";
import { BehaviorSubject, EMPTY, catchError, combineLatest, defer, finalize, from, mergeMap, switchMap } from "rxjs";
import { fetchFromBitswapRpc } from "@/lib/bitswap-rpc";
import { describeContent, mediaBytes, withoutMedia, type ContentSummary } from "@/lib/content-type";
import { createUploadReader, manifestOf, type FeedUpload } from "@/lib/upload-feed";
import { api$, client$ } from "@/state/chain.state";
import { formatBlockNumber } from "@/utils/format";

export const MAX_FEED_UPLOADS = 200;
// Media previews retain their bytes in memory; past this total, older uploads drop the preview and the label remains.
const MEDIA_BUDGET_BYTES = 64 * 1024 * 1024;

export interface UploadFeed {
  /** Newest first, with the chunks of a listed manifest folded into it. */
  uploads: FeedUpload[];
  /** First finalized block scanned on the current network. */
  startBlock?: number;
  /** Finalized blocks the client never reported, e.g. across a long disconnect. */
  gapBlockCount?: number;
  error?: string;
  blockFailures?: { count: number; last: string };
}

const EMPTY_FEED: UploadFeed = { uploads: [] };
const feedSubject = new BehaviorSubject<UploadFeed>(EMPTY_FEED);

function updateFeed(change: (feed: UploadFeed) => Partial<UploadFeed>): void {
  feedSubject.next({ ...feedSubject.value, ...change(feedSubject.value) });
}

function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

/**
 * `upload` with `firstChunk` set when it is a chunked file's manifest: taken from the feed when the
 * chunk is listed there with content, otherwise fetched from the node.
 */
async function attachFirstChunk(
  upload: FeedUpload,
  blockUploads: FeedUpload[],
  client: PolkadotClient,
): Promise<FeedUpload> {
  const cid = manifestOf(upload)?.chunks[0];
  if (cid === undefined) return upload;
  const chunkUpload =
    blockUploads.find((other) => other.cid === cid) ?? feedSubject.value.uploads.find((other) => other.cid === cid);
  const firstChunk = chunkUpload?.content ?? (await fetchChunkContent(client, cid));
  return firstChunk ? { ...upload, firstChunk } : upload;
}

async function fetchChunkContent(client: PolkadotClient, cid: string): Promise<ContentSummary | undefined> {
  try {
    return await describeContent(await fetchFromBitswapRpc(client, cid), CID.parse(cid).code);
  } catch (err) {
    // Only the file type is lost: the manifest row still shows its size and chunk count.
    console.warn(`[feed] failed to fetch chunk ${cid}:`, err);
    return undefined;
  }
}

/** `blockUploads` and `feedUploads` merged newest first, chunks folded into their manifests, capped and within the media budget. */
function mergeUploads(blockUploads: FeedUpload[], feedUploads: FeedUpload[]): FeedUpload[] {
  const all = [...blockUploads, ...feedUploads];
  const chunkCids = new Set(all.flatMap((upload) => manifestOf(upload)?.chunks ?? []));
  let media = 0;
  return all
    .filter((upload) => !chunkCids.has(upload.cid))
    .sort((left, right) => right.blockNumber - left.blockNumber || right.index - left.index)
    .slice(0, MAX_FEED_UPLOADS)
    .map((upload) => {
      media += mediaBytes(upload.content) + mediaBytes(upload.firstChunk);
      if (media <= MEDIA_BUDGET_BYTES) return upload;
      return { ...upload, content: withoutMedia(upload.content), firstChunk: withoutMedia(upload.firstChunk) };
    });
}

// Scans every finalized block from the moment a network connects, whether or not the feed page is
// open, so its history stays across navigation. Switching networks starts a new feed.
combineLatest([client$, api$])
  .pipe(
    switchMap(([client, api]) => {
      feedSubject.next(EMPTY_FEED);
      if (!client || !api) return EMPTY;
      return from(createUploadReader(client, api)).pipe(
        catchError((err) => {
          updateFeed(() => ({ error: `Failed to start: ${errorMessage(err)}` }));
          return EMPTY;
        }),
        switchMap((readUploads) => {
          let previous: BlockInfo | undefined;
          return client.finalizedBlock$.pipe(
            // `mergeMap` pins each block and picks its decoder synchronously, in finalization order;
            // a block left waiting behind a slow one would be unpinned once a later block finalizes.
            mergeMap((block) => {
              const gapLength = previous ? block.number - previous.number - 1 : 0;
              if (!previous) updateFeed(() => ({ startBlock: block.number }));
              if (gapLength > 0) updateFeed((feed) => ({ gapBlockCount: (feed.gapBlockCount ?? 0) + gapLength }));
              previous = block;
              // `defer` turns a failed pin into a failure of this block rather than of the subscription.
              return defer(() => {
                // Pin before the async reads so the block isn't released while they run.
                const release = client.hodlBlock(block.hash);
                const uploads = readUploads(block, gapLength > 0).then((blockUploads) =>
                  Promise.all(blockUploads.map((upload) => attachFirstChunk(upload, blockUploads, client))),
                );
                return from(uploads).pipe(finalize(release));
              }).pipe(
                catchError((err) => {
                  const last = `${formatBlockNumber(block.number)}: ${errorMessage(err)}`;
                  updateFeed((feed) => ({ blockFailures: { count: (feed.blockFailures?.count ?? 0) + 1, last } }));
                  return EMPTY;
                }),
              );
            }),
            catchError((err) => {
              updateFeed(() => ({ error: `Block subscription failed: ${errorMessage(err)}` }));
              return EMPTY;
            }),
          );
        }),
      );
    }),
  )
  .subscribe((blockUploads) => {
    if (blockUploads.length > 0) updateFeed((feed) => ({ uploads: mergeUploads(blockUploads, feed.uploads) }));
  });

export const [useUploadFeed] = bind(feedSubject, EMPTY_FEED);
