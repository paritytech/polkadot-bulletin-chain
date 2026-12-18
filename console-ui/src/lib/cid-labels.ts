// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: GPL-3.0-only

import { CidCodec, HashAlgorithm } from "@parity/bulletin-sdk";

const CODEC_NAMES: Record<number, string> = {
  [CidCodec.Raw]: "Raw",
  [CidCodec.DagPb]: "DAG-PB",
  [CidCodec.DagCbor]: "DAG-CBOR",
};

const HASH_NAMES: Record<number, string> = {
  [HashAlgorithm.Blake2b256]: "Blake2b-256",
  [HashAlgorithm.Sha2_256]: "SHA2-256",
  [HashAlgorithm.Keccak256]: "Keccak-256",
};

/** Multihash codes keyed by the runtime's `HashingAlgorithm` variants, as they arrive from chain metadata. */
export const RUNTIME_HASH_CODES: Record<"Blake2b256" | "Sha2_256" | "Keccak256", HashAlgorithm> = {
  Blake2b256: HashAlgorithm.Blake2b256,
  Sha2_256: HashAlgorithm.Sha2_256,
  Keccak256: HashAlgorithm.Keccak256,
};

export function hexCode(code: number): string {
  return `0x${code.toString(16)}`;
}

export function codecName(code: number): string {
  return CODEC_NAMES[code] ?? "Unknown";
}

export function hashName(code: number): string {
  return HASH_NAMES[code] ?? "Unknown";
}

/** Whether Bulletin stores data under CIDs with this multicodec. */
export function isKnownCodec(code: number): boolean {
  return code in CODEC_NAMES;
}

/** Whether Bulletin hashes data with this multihash algorithm. */
export function isKnownHash(code: number): boolean {
  return code in HASH_NAMES;
}

/** e.g. `Raw / 0x55` */
export function codecLabel(code: number): string {
  return `${codecName(code)} / ${hexCode(code)}`;
}

/** e.g. `Blake2b-256 / 0xb220` */
export function hashLabel(code: number): string {
  return `${hashName(code)} / ${hexCode(code)}`;
}

/** Chain metadata reports the hashing algorithm as a variant name, not a multicodec code. */
export function runtimeHashName(type: string): string {
  const code = RUNTIME_HASH_CODES[type as keyof typeof RUNTIME_HASH_CODES];
  return code === undefined ? type : hashName(code);
}
