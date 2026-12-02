// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import type { bulletin_paseo_next_v2 } from "@polkadot-api/descriptors";
import { Blake2256, Keccak256, type Codec } from "@polkadot-api/substrate-bindings";
import { CID } from "multiformats/cid";
import * as digest from "multiformats/hashes/digest";
import type { BlockInfo, HexString, PolkadotClient, SS58String, TypedApi } from "polkadot-api";
import { RUNTIME_HASH_CODES } from "@/lib/cid-labels";
import { describeContent, type ContentPreview, type ContentSummary } from "@/lib/content-type";
import { buildExtrinsicDecoder, decodeExtrinsic, type DecodedExtrinsic, type ExtrinsicDecoder } from "@/lib/decode-extrinsic";
import { entryKindOf } from "@/state/storage.state";
import { hexToBytes } from "@/utils/format";

export type Uploader =
  | { kind: "signed"; account: SS58String }
  /** `HopPromotion.promote*`: `account` signed the data it submitted to HOP, a collator stored it. */
  | { kind: "hop"; account: SS58String }
  /** Unsigned `store`, authorized for the data's preimage rather than for an account. */
  | { kind: "unsigned" }
  | { kind: "undecoded" };

export function uploaderAccount(uploader: Uploader): SS58String | undefined {
  return "account" in uploader ? uploader.account : undefined;
}

export function manifestOf(upload: FeedUpload): Extract<ContentPreview, { kind: "manifest" }> | undefined {
  const preview = upload.content?.preview;
  return preview?.kind === "manifest" ? preview : undefined;
}

export interface FeedUpload {
  blockNumber: number;
  /** Position in `TransactionStorage.Transactions[blockNumber]`. */
  index: number;
  timestamp: number;
  cid: string;
  size: number;
  uploader: Uploader;
  /** Absent when the data isn't a direct argument of the extrinsic, e.g. a store inside a batch. */
  content?: ContentSummary;
  /** For a chunked file's manifest, the content of its first chunk, which contains the file's header. */
  firstChunk?: ContentSummary;
}

/**
 * Returns a reader for a block's uploads: its `Store` entries in `Transactions` order (renewals skipped),
 * with accounts in the chain's SS58 format. Call the reader for each finalized block in order, with
 * `afterGap` set when blocks before it were skipped: a runtime upgrade switches the extrinsic decoder.
 */
export async function createUploadReader(
  client: PolkadotClient,
  api: TypedApi<typeof bulletin_paseo_next_v2>,
): Promise<(block: BlockInfo, afterGap: boolean) => Promise<FeedUpload[]>> {
  let decoder = buildExtrinsicDecoder(client);
  await decoder;
  const switchDecoder = (at: HexString) => {
    const next = buildExtrinsicDecoder(client, at);
    decoder = next;
    // Retry from the latest finalized block rather than failing every later block after a lost fetch.
    next.catch(() => {
      if (decoder === next) decoder = buildExtrinsicDecoder(client);
    });
  };

  return async (block, afterGap) => {
    // An upgrade among skipped blocks goes unseen, so this block's own metadata applies.
    if (afterGap) switchDecoder(block.hash);
    // The upgrading block's extrinsics were built for the previous runtime.
    const blockDecoder = decoder;
    if (block.hasNewRuntime) switchDecoder(block.hash);

    const entries = await api.query.TransactionStorage.Transactions.getValue(block.number, { at: block.hash });
    const stores = (entries ?? [])
      .map((entry, index) => ({ entry, index }))
      .filter(({ entry }) => entryKindOf(entry) === "Store");
    if (stores.length === 0) return [];

    const [body, timestamp, extrinsicDecoder] = await Promise.all([
      client.getBlockBody(block.hash),
      api.query.Timestamp.Now.getValue({ at: block.hash }),
      blockDecoder,
    ]);
    const extrinsics = new Map<number, DecodedExtrinsic | undefined>();

    return Promise.all(
      stores.map(async ({ entry, index }) => {
        if (!extrinsics.has(entry.extrinsic_index)) {
          extrinsics.set(entry.extrinsic_index, tryDecode(body[entry.extrinsic_index], extrinsicDecoder));
        }
        const extrinsic = extrinsics.get(entry.extrinsic_index);
        const codec = Number(entry.cid_codec);
        const multihash = digest.create(RUNTIME_HASH_CODES[entry.hashing.type], hexToBytes(entry.content_hash));
        const cid = CID.createV1(codec, multihash).toString();
        const data = extrinsic?.args?.data;
        // A parser error drops this upload's preview; the block's other uploads remain.
        const content =
          data instanceof Uint8Array && data.length === entry.size
            ? await describeContent(data, codec).catch((err) => {
                console.error(`[feed] failed to describe ${cid}:`, err);
                return undefined;
              })
            : undefined;
        return {
          blockNumber: block.number,
          index,
          timestamp: Number(timestamp),
          cid,
          size: entry.size,
          uploader: resolveUploader(extrinsic, extrinsicDecoder.accountId),
          content,
        };
      }),
    );
  };
}

function tryDecode(bytes: Uint8Array | undefined, decoder: ExtrinsicDecoder): DecodedExtrinsic | undefined {
  if (!bytes) return undefined;
  try {
    return decodeExtrinsic(bytes, decoder);
  } catch (err) {
    console.error("[feed] extrinsic decoding failed:", err);
    return undefined;
  }
}

function resolveUploader(extrinsic: DecodedExtrinsic | undefined, accountId: Codec<SS58String>): Uploader {
  if (!extrinsic) return { kind: "undecoded" };
  if (extrinsic.signed) return extrinsic.signer ? { kind: "signed", account: extrinsic.signer } : { kind: "undecoded" };
  const signer = extrinsic.args?.signer as { type: string; value: HexString } | undefined;
  if (extrinsic.pallet === "HopPromotion" && signer) {
    return { kind: "hop", account: accountId.dec(deriveMultiSignerAccount(signer.type, hexToBytes(signer.value))) };
  }
  return { kind: "unsigned" };
}

/** sp-runtime's `MultiSigner::into_account`. */
function deriveMultiSignerAccount(type: string, key: Uint8Array): Uint8Array {
  if (type === "Ecdsa") return Blake2256(key);
  if (type === "Eth") {
    // The key's 20-byte Ethereum address padded with 0xEE, the `pallet_revive` mapping.
    const account = new Uint8Array(32).fill(0xee);
    account.set(Keccak256(key).subarray(12));
    return account;
  }
  return key;
}
