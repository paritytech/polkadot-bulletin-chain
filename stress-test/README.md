# Bulletin Chain Stress Test

> [!WARNING]
> This is a reference implementation provided for research, experimentation, and developer education. This code has not been fully audited. It is actively under development and may contain bugs, vulnerabilities, or incomplete features. It is not recommended for production use without independent review. Use at your own risk.

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](../LICENSE)
[![Status: experimental](https://img.shields.io/badge/status-experimental-yellow.svg)](#)

> Part of the [Polkadot Bulletin Chain](https://github.com/paritytech/polkadot-bulletin-chain).

CLI tool and integration test suite for benchmarking write throughput and Bitswap read performance of the Bulletin Chain.

## Prerequisites

### Rust Toolchain

The project requires a nightly Rust toolchain for WASM compilation and formatting:

```bash
# Install Rust via rustup (if not already installed)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Add nightly toolchain (needed for cargo fmt and WASM builds)
rustup toolchain install nightly
rustup component add rustfmt --toolchain nightly

# Add WASM target (needed for runtime builds)
rustup target add wasm32-unknown-unknown --toolchain nightly
```

### Build the Stress Test Binary

```bash
cargo build --release -p bulletin-stress-test
```

The binary is at `./target/release/bulletin-stress-test`.

### Parachain Binaries (for zombienet tests)

Parachain tests require two external binaries from the Polkadot SDK. These must be compatible with the node version tracked in `.github/env` as `POLKADOT_NODE_VERSION` (`a6871c6d...`).

**Option A: Download from Polkadot SDK releases**

Download `polkadot` and `polkadot-parachain` from the [polkadot-sdk releases](https://github.com/paritytech/polkadot-sdk/releases) page. Pick a release whose tag matches (or is close to) that commit.

```bash
# Example: download and make executable
chmod +x polkadot polkadot-parachain
```

**Option B: Build from source**

```bash
git clone https://github.com/paritytech/polkadot-sdk.git
cd polkadot-sdk
git checkout a6871c6d1cba2be86b611ca1084bff2b28e7f16d

# Build the relay chain validator
cargo build --release -p polkadot

# Build the parachain omni-node (collator)
cargo build --release -p polkadot-parachain-bin
```

The binaries will be at `target/release/polkadot` and `target/release/polkadot-parachain`.

**Automated setup** (recommended): from the repo root run

```bash
just binaries-polkadot
just binaries-chain-spec-builder
```

This fetches `polkadot`, `polkadot-omni-node`, `polkadot-prepare-worker`, `polkadot-execute-worker`, and `chain-spec-builder` into `<repo>/.polkadot-binaries/` (gitignored). When `POLKADOT_NODE_VERSION` is a 40-char commit hash, the script builds from source with `SKIP_WASM_BUILD=1`; macOS arm64 and Linux x86_64 release-tag assets are downloaded directly. See the top-level README for full details.

Then set the env vars (replace `<dir>` with the path printed by `just binaries-polkadot`):

```bash
export POLKADOT_RELAY_BINARY_PATH=<dir>/polkadot
export POLKADOT_PARACHAIN_BINARY_PATH=<dir>/polkadot-omni-node
```

### Parachain Chain Spec

The chain spec at `zombienet/bulletin-westend-spec.json` (Para ID 1010, westend-local relay) embeds the runtime WASM blob. **You must regenerate it after any runtime changes**, otherwise zombienet tests will run with a stale runtime:

```bash
just chain-spec westend
```

This builds the `bulletin-westend-runtime` from polkadot-sdk, at the ref in `scripts/runtimes-matrix.json`, and embeds the WASM into the spec via `chain-spec-builder`.

### zombienet-sdk

The zombienet tests use `zombienet-sdk` as a Rust dependency (not the standalone zombienet CLI binary). No separate installation is needed — `cargo test` fetches it automatically.

The only requirement is setting `ZOMBIE_PROVIDER=native` to use native process spawning instead of Docker.

## CLI Usage

```bash
bulletin-stress-test [OPTIONS] <COMMAND>
```

### Global Options

| Option | Default | Description |
|--------|---------|-------------|
| `--ws-url <URL>` | `ws://127.0.0.1:9944` | WebSocket URL(s), comma-separated for multi-node submission (e.g. `ws://rpc1:9944,ws://rpc2:9955`). First URL is used for control (authorization, monitoring); all are used for submission. |
| `--p2p-multiaddr <ADDR>` | auto-discovered | Node's P2P multiaddr for Bitswap (discovered via RPC if omitted) |
| `--authorizer-seed <SEED>` | `//Alice` | Seed for the authorizer account (must be in runtime's Authorizer origin) |
| `--iterations <N>` | `512` | Number of unique items for Bitswap read tests |
| `--submitters <N>` | `4` | WebSocket RPC connections for store submission (one worker per connection). Actual count is `max(N, 8)`. Increase for remote RPCs. |
| `--target-blocks <N>` | `5` | Number of measured blocks with transactions per variant. The monitor counts best blocks and stops when the target is reached. |
| `--iteration-blocks <N>` | `20` | Measured blocks worth of transactions per pipeline iteration (chunk size) |
| `--mix-seed <N>` | OS entropy | Seed for random payload-size draws in MIXED mode (reproducible runs) |
| `--output <FORMAT>` | `text` | Output format: `text` or `json` |
| `--output-file <PATH>` | none | JSON output file, flushed after every variant so partial results survive crashes |
| `--prometheus-port <PORT>` | disabled | Serve Prometheus metrics on `0.0.0.0:<PORT>` for the lifetime of the process (see [Prometheus metrics](#prometheus-metrics)) |
| `--loop-interval-secs <N>` | disabled | Re-run the selected command forever, sleeping `N` seconds between runs. A failed run logs and continues. Pair with `--prometheus-port` for long-running deployments. |

### Commands

#### `throughput [block-capacity]`

Measures write throughput by filling blocks with storage transactions across payload sizes.

```bash
# Run all fixed payload sizes against a local dev node
./target/release/bulletin-stress-test --ws-url ws://127.0.0.1:9944 throughput

# Run specific variants only
./target/release/bulletin-stress-test throughput --variants "1KB,128KB,1MB"

# Run weighted mixed-size workload (real-world distribution)
./target/release/bulletin-stress-test throughput --variants MIXED

# Reproducible mixed run
./target/release/bulletin-stress-test throughput --variants MIXED --mix-seed 42
```

**Fixed variants**: 1KB, 4KB, 32KB, 128KB, 512KB, 1MB, 2MB.

**MIXED mode**: weighted distribution simulating real-world traffic (1KB 23%, 4KB 15%, 32KB 12%, 128KB 17.5%, 512KB 15.5%, 1MB 9%, 2MB 8%). Each account draws a random payload size from this distribution.

For each variant, the tool:
1. Queries chain limits (block weight, length, max transactions) to calculate capacity
2. Creates unique one-shot accounts (fresh derivation per run to avoid nonce collisions)
3. Signs store extrinsics with look-ahead (batch N+1 signed concurrently while batch N is dispatched)
4. Authorizes accounts on-chain, then submits via fire-and-forget RPC (`author_submitExtrinsic`)
5. Monitors blocks via events (lightweight, no block body fetch) and tracks per-block bytes via content hash mapping
6. Stops after `--target-blocks` measured blocks with transactions
7. Waits for finalization of measured blocks before computing results
8. Drains the transaction pool before proceeding to the next variant

The `--variants` flag accepts a comma-separated list of size labels (e.g. `"1KB,128KB,1MB"`) or `MIXED`.

#### `bitswap [b2]`

Measures Bitswap (IPFS) read performance by sweeping concurrency levels (1, 2, 4, 8, 16, 32, 64 simultaneous clients).

```bash
# Run with 128 items (128 x 128KB = 16MB stored)
./target/release/bulletin-stress-test --iterations 128 bitswap

# Smaller run for quick smoke test
./target/release/bulletin-stress-test --iterations 32 bitswap
```

Stores `--iterations` unique 128KB items on-chain, then creates N independent Bitswap clients at each concurrency level. Each client reads all items sequentially while all N clients run in parallel. Reports aggregate reads/s, latency percentiles, and data integrity verification per level.

#### `hop read-throughput`

Measures how fast parallel clients write to the HOP pool and then read from it.

```bash
# 1 GiB (1024 x 1 MiB) from 8 parallel writers with 8 accounts over two nodes,
# then 32 parallel readers
./target/release/bulletin-stress-test \
  --ws-url "ws://collator-1:9944,ws://collator-2:9944" \
  --hop-submitters 8 \
  hop read-throughput --items 1024 --payload-size 1048576 --writers 8 --concurrency 32
```

The scenario has three phases:

1. **Fill**: `--writers` parallel writers submit `--items` payloads of `--payload-size` bytes (default 1 MiB), divided equally between the writers. Writer `i` submits to node `i % nodes` and starts with submitter account `i % hop-submitters`; it changes to the next account on a rate limit or an exceeded byte quota. The default writer count is the larger of the node count and `--hop-submitters`. Without `--hop-submitters`, the scenario uses one account per `--writers` writer. Accounts that have an authorization at the best block do not get a new one, so a repeat run does not send an authorize transaction. Every payload is new random data from the operating system, so it is not compressible and does not repeat between runs or loop iterations. The result reports this phase as write throughput (`throughput_tps`, `throughput_bytes_per_sec`) and inclusion latency (the `hop_submit` request time).
2. **Claim**: `--concurrency` readers claim every entry once. Each reader opens one connection per node before the measurement starts. A separate thread pool checks every payload against its content hash, so the check does not delay the readers. The result reports this phase as read throughput (`reads_per_sec`, `read_bytes_per_sec`) and retrieval latency.
3. **Ack**: the readers ack every entry to release the pool bytes. The read throughput does not include this phase.

The result also reports the stress tool's CPU use per phase (`write_client_cpu_utilization`, `read_client_cpu_utilization`, as a fraction of the available cores). At 0.8 or more the tool prints a warning: the throughput is then a limit of the stress tool and not of the node. Give the tool more cores or run more instances in that case.

Limits to check before a large run:
- A HOP payload can be at most 2 MiB (`MAX_DATA_SIZE` in the node's HOP code). HOP sends payloads as hex inside JSON-RPC, so the node's `--rpc-max-request-size` and `--rpc-max-response-size` (default 15 MB) must be at least twice the payload size.
- Each node needs `items x payload-size / nodes` bytes below `--hop-max-pool-size`. If a pool is full, the fill phase for that node ends and the claim phase reads the entries that exist.
- Each account can store `--hop-max-user-size` bytes per node, so `--hop-submitters` must be at least `items x payload-size / nodes / hop-max-user-size`.
- The claim phase must finish before `--hop-retention-secs` expires the entries.

For a longer run, add `--duration <seconds>`. The cycle of fill, claim and ack then repeats until the time is over; `--items` is the size of one cycle. The ack phase of each cycle releases the pool bytes and the account quotas, so the run length does not depend on the pool size. The result contains all cycles: write throughput is all bytes over the sum of the fill phases, read throughput is all bytes over the sum of the claim phases.

```bash
# 256 MiB per cycle, repeat for 10 minutes
./target/release/bulletin-stress-test --ws-url "ws://collator-1:9944,ws://collator-2:9944" \
  hop read-throughput --items 256 --payload-size 1048576 --writers 8 --concurrency 32 --duration 600
```

On a node with rate limits, each account can submit a burst (`--hop-submit-burst`, `--hop-bandwidth-burst-mib`) and then only the sustained rate. A long run with few accounts then measures the rate limiter; use more accounts (`--hop-submitters`) or a node with `--hop-disable-rate-limit`.

`hop all` and `full` do not include this scenario.

#### `bitswap bulk-read` and `bitswap rpc-read`

Both read data that exists on the chain (for example the items of an earlier `throughput` run). They find the items in the `TransactionStorage::Transactions` storage, limited by `--read-size` bytes and the `--min-size` / `--max-size` filter, and `--read-concurrency` readers repeat them.

- `bulk-read` uses the p2p Bitswap protocol. Each reader is a separate p2p client.
- `rpc-read` calls the `bitswap_v1_get` RPC. Each reader is one WebSocket connection, distributed over the `--ws-url` list. It checks every reply against the content hash.

```bash
# 15 minutes of p2p reads of the 512 KB items, 16 readers
./target/release/bulletin-stress-test --ws-url ws://collator-1:9944 \
  bitswap bulk-read --duration 900 --read-concurrency 16 --min-size 524288 --max-size 524288

# the same over RPC
./target/release/bulletin-stress-test --ws-url ws://collator-1:9944 \
  bitswap rpc-read --duration 900 --read-concurrency 16 --min-size 524288 --max-size 524288
```

Without `--duration` the run ends after `--read-size` bytes.

`--batch-size` sets the number of CIDs per request:

- `bulk-read`: CIDs per p2p wantlist, 1 to 16.
- `rpc-read`: 1 uses `bitswap_v1_get` (one CID per call). 2 to 64 uses the `bitswap_unstable_stream` subscription: one request with that number of distinct CIDs, and the node sends each item as it resolves. The latency of an item is the time from the request to its event. The `variant` label is then `bitswap-rpc-read-b<batch size>`.

`--item-selection` sets which items are read:

- `storage-order` (default): the first `--read-size` bytes in storage order, read in that order. The readers of one instance share the list, so each item is read once per pass. Instances with the same options read the same items at the same time, so one instance's reads put the items in the node's cache for the others.
- `random`: the tool scans all matching items, takes a random sample of `--read-size` bytes and reads it in random order. Each instance draws its own sample. Use it to read data that is not in the node's cache, with a `--read-size` larger than the node's memory.

#### `full`

Runs all test suites sequentially (throughput + bitswap).

```bash
./target/release/bulletin-stress-test --output json full > results.json

# With crash-safe incremental output
./target/release/bulletin-stress-test --output-file results.json full
```

## Running Against Remote Endpoints

The stress test can target any live Bulletin Chain node via its public WebSocket endpoint. The authorizer seed must correspond to an account in the runtime's Authorizer origin on that chain.

### Single-Node (e.g. Westend Bulletin)

```bash
./target/release/bulletin-stress-test \
  --ws-url 'wss://westend-bulletin-rpc.polkadot.io' \
  --authorizer-seed '//Alice' \
  --submitters 16 \
  --target-blocks 100 \
  --output-file westend-results.json \
  throughput --variants "32KB"
```

Key considerations for remote endpoints:
- **Increase `--submitters`**: Remote RPCs have higher latency; use 8-32 submitters to keep the pool saturated. Workers use fire-and-forget RPC for maximum throughput.
- **Increase `--target-blocks`**: More blocks give more statistically significant results. The tool automatically calculates accounts needed.
- **Use `--output-file`**: Results are flushed after each variant, so partial results survive crashes or network interruptions.
- **Ctrl+C**: First signal stops gracefully (finishes current variant, prints results). Second signal force-exits.
- **Bitswap tests require P2P access**: The `bitswap` command needs a direct P2P connection to the node, which is usually not available through public RPC endpoints.

### Multi-Node Submission

For parachains or multi-validator networks, submit to multiple RPC endpoints to increase throughput:

```bash
./target/release/bulletin-stress-test \
  --ws-url "wss://rpc1.example.com,wss://rpc2.example.com" \
  --submitters 16 \
  --target-blocks 200 \
  --output-file results.json \
  throughput
```

The first URL is used for control operations (authorization, block monitoring); all URLs are used for transaction submission. Submitters are distributed round-robin across URLs.

### Several Instances On Different Hosts

One host can be the limit of a test. To use several hosts, start the same command on each host with the same `--run-id` and a different `--instance-id`:

```bash
# host A
./target/release/bulletin-stress-test --run-id 2026-12-15-a --instance-id host-a \
  --ws-url "ws://collator-1:9944,ws://collator-2:9944" --prometheus-port 9615 \
  hop read-throughput --items 1024 --writers 8 --concurrency 32

# host B: the same command with --instance-id host-b
```

- `--run-id` becomes the `run_id` label of every metric and a field of every result. Counters and histogram buckets of all instances add up per run, for example `sum by (run_id) (rate(bulletin_stress_read_bytes_total[1m]))`.
- `--instance-id` becomes the `instance_id` label and result field, and a part of every derived account seed (block-capacity, `bitswap b2`, HOP submitters), so instances do not use the same accounts.
- The block-capacity monitor counts only the transactions of its own instance.
- Do not add or average the `bulletin_stress_result_*` gauges of several instances; they are per-instance values. Use the counters.
- The tool does not start or synchronize the instances. Start them at about the same time.
- Instances with the same `--authorizer-seed` that send authorize transactions at the same moment can collide on the authorizer nonce. HOP accounts that have an authorization are not authorized again, so a second start avoids the collision; for the other scenarios, start the instances a few seconds apart or use different authorizer accounts.

## Prometheus Metrics

With `--prometheus-port <PORT>` the tool serves a Prometheus exposition endpoint on
`0.0.0.0:<PORT>/metrics` for the lifetime of the process. Combined with
`--loop-interval-secs <N>` this turns the tool into a long-running load generator (e.g. a
Kubernetes Deployment) whose live counters can be graphed next to node-side metrics
(`substrate_sub_txpool_*`, `substrate_proposer_*`, `substrate_block_height`, ...):

```bash
./target/release/bulletin-stress-test \
  --ws-url 'wss://rpc1.example.com,wss://rpc2.example.com' \
  --prometheus-port 9615 \
  --loop-interval-secs 300 \
  --target-blocks 50 \
  throughput --variants "32KB,1MB"
```

All metrics are prefixed `bulletin_stress_` and carry a `variant` label: the payload-size label
for block-capacity variants (`1KB` ... `2MB`, `mixed`), or a scenario slug otherwise
(`sequential-upload`, `renew`, `hop-submit-100KB`, `hop-full-cycle`, `hop-group`,
`hop-pool-fill`, `hop-mixed`, `hop-read-w<writers>-c<readers>`, `bitswap-b2-c<concurrency>`,
`bitswap-bulk-read`). With `--run-id` and `--instance-id`, every metric also has the labels
`run_id` and `instance_id`.

The write path uses two separate counts. `tx_offered_*`, `tx_accepted_*`, `tx_abandoned_*` and
`tx_confirmed_*` count **unique transactions** and increment once per extrinsic.
`submit_attempts_total` counts **RPC calls**. A transaction that required five calls adds one to
`offered` and five to `attempts`:

```text
attempts >= offered                          # equal means no retries
retries per transaction = attempts / offered - 1
offered = accepted + abandoned + in-flight   # in-flight = a worker is still retrying it
```

An abandoned transaction is not always lost data. `reason="already_imported"` means the node
already contains the transaction and this worker stopped tracking it. Every write-path
`_bytes_total` counts uncompressed **payload** bytes, so offered, accepted, abandoned and
confirmed bytes are directly comparable. Wire size uses a separate metric,
`bulletin_stress_tx_accepted_encoded_bytes_total`.

Live metrics (updated at event time while a run is in flight):

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `bulletin_stress_tx_offered_total` | counter | `variant` | Store extrinsics the tool started submitting, once per extrinsic (block-capacity pipeline) |
| `bulletin_stress_tx_offered_bytes_total` | counter | `variant` | Uncompressed payload bytes offered |
| `bulletin_stress_tx_accepted_total` | counter | `variant` | Store extrinsics accepted into a transaction pool, once per extrinsic |
| `bulletin_stress_tx_accepted_bytes_total` | counter | `variant` | Uncompressed payload bytes accepted into a pool |
| `bulletin_stress_tx_accepted_encoded_bytes_total` | counter | `variant` | SCALE-encoded extrinsic bytes accepted (wire size, incl. signature/call overhead) |
| `bulletin_stress_tx_abandoned_total` | counter | `variant`, `reason` | Store extrinsics the worker stopped tracking, once per extrinsic (`dropped`, `already_imported`, `stale_nonce`, `future_nonce`, `connection_dead`, `other`) |
| `bulletin_stress_tx_abandoned_bytes_total` | counter | `variant`, `reason` | Uncompressed payload bytes of abandoned extrinsics |
| `bulletin_stress_submit_attempts_total` | counter | `variant`, `outcome` | Submission RPC calls, one per call (`accepted`, `pool_full`, `banned`, `exhausts_resources`, `dropped`, `already_imported`, `stale_nonce`, `future_nonce`, `connection_dead`, `other`) |
| `bulletin_stress_tx_confirmed_total` | counter | `variant` | Store transactions confirmed in finalized blocks |
| `bulletin_stress_tx_confirmed_bytes_total` | counter | `variant` | Uncompressed payload bytes confirmed in finalized blocks |
| `bulletin_stress_blocks_observed_total` | counter | `variant` | Finalized blocks observed by the block monitor (including empty ones) |
| `bulletin_stress_block_txs` | histogram | `variant` | Store transactions per observed block (block-fullness distribution; buckets up to the 512-tx cap) |
| `bulletin_stress_block_bytes` | histogram | `variant` | Uncompressed payload bytes per observed block (buckets 64 KB to 12 MB, narrow between 8 MB and 9 MB). Substrate has no block-size-in-bytes metric, so this is the only per-block size distribution |
| `bulletin_stress_latency_seconds` | histogram | `variant`, `kind` | End-to-end latency (`inclusion`, `finalization`, `retrieval`); buckets from 1 ms to 120 s |
| `bulletin_stress_reads_total` | counter | `variant`, `outcome` | Read attempts, Bitswap fetch or HOP claim (`success` / `failure`) |
| `bulletin_stress_read_bytes_total` | counter | `variant` | Payload bytes downloaded by successful reads |
| `bulletin_stress_hop_submits_total` | counter | `variant`, `outcome` | `hop_submit` RPC calls, one per call (`accepted`, `pool_full`, `quota_exceeded`, `rate_limited`, `connection_dead`, `other`); `hop read-throughput` only |
| `bulletin_stress_hop_submit_bytes_total` | counter | `variant` | Payload bytes of accepted `hop_submit` calls; `hop read-throughput` only |
| `bulletin_stress_hop_acks_total` | counter | `variant`, `outcome` | `hop_ack` RPC calls (`success` / `failure`); `hop read-throughput` only |

Run lifecycle:

| Metric | Type | Labels | Description |
|--------|------|--------|-------------|
| `bulletin_stress_runs_total` | counter | `outcome` | Finished runs (`ok` / `failed` / `cancelled`); one run per invocation or loop iteration |
| `bulletin_stress_run_in_progress` | gauge | — | 1 while a run is executing |
| `bulletin_stress_run_start_timestamp_seconds` | gauge | — | Unix timestamp of the most recent run start |
| `bulletin_stress_variant_active` | gauge | `variant` | 1 while the labeled block-capacity or `hop-read-w<writers>-c<readers>` variant is running |

End-of-variant summaries (mirrors of the JSON report, set once per completed variant):

| Metric | Type | Labels |
|--------|------|--------|
| `bulletin_stress_result_throughput_tx_per_sec` | gauge | `variant` |
| `bulletin_stress_result_throughput_bytes_per_sec` | gauge | `variant` |
| `bulletin_stress_result_avg_tx_per_block` | gauge | `variant` |
| `bulletin_stress_result_peak_tx_per_block` | gauge | `variant` |
| `bulletin_stress_result_latency_seconds` | gauge | `variant`, `kind`, `quantile` (`p50`, `p90`, `p99`, `min`, `max`, `mean`) |
| `bulletin_stress_result_reads_per_sec` | gauge | `variant` |
| `bulletin_stress_result_read_bytes_per_sec` | gauge | `variant` |
| `bulletin_stress_result_client_cpu_utilization` | gauge | `variant`, `phase` (`write`, `read`); fraction of the stress tool's CPU cores in use, `hop read-throughput` only |

Notes:
- Live write-path counters are currently wired into the block-capacity pipeline (the
  `throughput` command); `sequential-upload`, `renew`, and HOP submissions report through the
  `bulletin_stress_result_*` summaries (HOP and Bitswap additionally feed the live latency
  histogram and read counters).
- In loop mode, `--output-file` is rewritten each run with that run's results; counters and
  histograms accumulate monotonically across runs, so `rate()` / `increase()` work as usual.

Dashboard queries for `hop read-throughput` (the `variant` label is `hop-read-w<writers>-c<readers>`, so
one panel can compare writer and reader counts):

| Panel | Query |
|-------|-------|
| Live read rate (bytes/s) | `sum by (variant) (rate(bulletin_stress_read_bytes_total{variant=~"hop-read-.*"}[1m]))` |
| Live claims per second, by outcome | `sum by (variant, outcome) (rate(bulletin_stress_reads_total{variant=~"hop-read-.*"}[1m]))` |
| Claim latency p99 | `histogram_quantile(0.99, sum by (le, variant) (rate(bulletin_stress_latency_seconds_bucket{variant=~"hop-read-.*",kind="retrieval"}[1m])))` |
| Live write rate (bytes/s) | `sum by (variant) (rate(bulletin_stress_hop_submit_bytes_total[1m]))` |
| Fill rejections, by cause | `sum by (variant, outcome) (rate(bulletin_stress_hop_submits_total{outcome!="accepted"}[1m]))` |
| Submit latency p99 | `histogram_quantile(0.99, sum by (le, variant) (rate(bulletin_stress_latency_seconds_bucket{variant=~"hop-read-.*",kind="inclusion"}[1m])))` |
| Ack failures | `sum by (variant) (increase(bulletin_stress_hop_acks_total{outcome="failure"}[5m]))` |
| Last run: read rate (bytes/s) | `bulletin_stress_result_read_bytes_per_sec{variant=~"hop-read-.*"}` |
| Last run: write rate (bytes/s) | `bulletin_stress_result_throughput_bytes_per_sec{variant=~"hop-read-.*"}` |
| Last run: stress tool CPU use per phase (0 to 1) | `bulletin_stress_result_client_cpu_utilization{variant=~"hop-read-.*"}` |
| Run timeline | `bulletin_stress_variant_active{variant=~"hop-read-.*"}` |

## Zombienet Integration Tests

Automated tests that spawn ephemeral local networks, run the stress test CLI as a subprocess, and validate results against expectations tables.

### Prerequisites Checklist

Before running zombienet tests, ensure you have:

1. **Stress test binary** — built automatically by `cargo test`
2. **Parachain binaries**: `polkadot` + `polkadot-parachain` (see [Parachain Binaries](#parachain-binaries-for-zombienet-tests)) and the chain spec at `zombienet/bulletin-westend-spec.json`
3. **Environment variable**: `ZOMBIE_PROVIDER=native` (required for all tests)

### Environment Variables

**Required for all tests:**

| Variable | Description |
|----------|-------------|
| `ZOMBIE_PROVIDER=native` | Use native process spawning (not Docker). **Required.** |
| `RUST_LOG=info` | Recommended. Required to see CLI subprocess progress logs during test execution. |

**Parachain tests:**

| Variable | Default | Description |
|----------|---------|-------------|
| `POLKADOT_RELAY_BINARY_PATH` | `polkadot` (on PATH) | Path to the relay chain validator binary |
| `POLKADOT_PARACHAIN_BINARY_PATH` | `polkadot-parachain` (on PATH) | Path to the parachain omni-node binary |
| `PARACHAIN_CHAIN_SPEC_PATH` | `./zombienet/bulletin-westend-spec.json` | Path to the parachain chain spec |
| `RELAY_CHAIN` | `westend-local` | Relay chain identifier |
| `PARACHAIN_ID` | `1010` | Parachain ID |

### Running Tests

Always use `--test-threads=1` — tests share a single zombienet network and must run sequentially.

```bash
# Set common env vars (adjust paths to your binaries)
export ZOMBIE_PROVIDER=native
export RUST_LOG=info
export POLKADOT_RELAY_BINARY_PATH=/path/to/polkadot
export POLKADOT_PARACHAIN_BINARY_PATH=/path/to/polkadot-parachain

# Run ALL tests (throughput variants + bitswap)
cargo test -p bulletin-stress-test --test zombienet \
  -- --nocapture --test-threads=1

# Run all throughput variants
cargo test -p bulletin-stress-test --test zombienet test_parachain_throughput \
  -- --nocapture --test-threads=1

# Run a single throughput variant (e.g. 32KB)
cargo test -p bulletin-stress-test --test zombienet test_parachain_throughput_32kb \
  -- --nocapture --test-threads=1

# Bitswap concurrent read
cargo test -p bulletin-stress-test --test zombienet test_parachain_bitswap_read \
  -- --nocapture --test-threads=1
```

All throughput variant tests share a single zombienet network (spawned on first use). The network stays alive across tests within the same `cargo test` invocation.

### Test Matrix

#### Throughput (one test per payload size)

| Test | Variant | Expected |
|------|---------|----------|
| `test_parachain_throughput_1kb` | 1KB | success |
| `test_parachain_throughput_4kb` | 4KB | success |
| `test_parachain_throughput_32kb` | 32KB | success |
| `test_parachain_throughput_128kb` | 128KB | success |
| `test_parachain_throughput_512kb` | 512KB | success |
| `test_parachain_throughput_1mb` | 1MB | success |
| `test_parachain_throughput_2mb` | 2MB | success |
| `test_parachain_throughput_2050kb` | 2050KB | success |
| `test_parachain_throughput_4mb` | 4MB | rejection (WASM OOM) |
| `test_parachain_throughput_5mb` | 5MB | rejection |
| `test_parachain_throughput_7mb` | 7MB | rejection |
| `test_parachain_throughput_7_5mb` | 7.5MB | rejection |
| `test_parachain_throughput_8mb` | 8MB | rejection |
| `test_parachain_throughput_10mb` | 10MB | rejection |

#### Bitswap

| Test | What it validates |
|------|-------------------|
| `test_parachain_bitswap_read` | All 7 concurrency levels (1..64): reads > 0, failures = 0, data verified |

### Expected Results

The zombienet tests validate results against per-variant expectations tables:

Payload sizes up to 2050KB expected to succeed. 4MB+ may OOM during WASM block import on non-authoring nodes (the WASM freeing-bump allocator has a 16MB heap limit; chunking in `do_store` requires ~2x the payload size in concurrent allocations).

### Network Topology

Parachain (6 nodes):
```
  2 relay validators (alice, bob)  -- westend-local
         |                |
   collator-1      collator-2     -- 2 collators, both author blocks
         | gossip        | gossip
      rpc-1           rpc-2       -- 2 full nodes (non-collating)
         | ws://         | ws://
            stress-test           -- splits submitters across RPC nodes
```
- 2 relay validators run `westend-local`
- 2 collators with `--ipfs-server`, `--pool-kbytes=65536` (64MB tx pool)
- 2 RPC full nodes (non-collating) with 64MB tx pool
- Embedded relay chain forced to libp2p backend (`--network-backend=libp2p`)
- Stress test submits to RPC nodes; transactions propagate via gossip to collators
- Waits for relay session change (~20 blocks) before parachain starts collating

## Output

### Text Output

Prints a summary table per scenario with throughput, latency percentiles, and block statistics. When multiple variants are run, a combined summary table is printed at the end.

### JSON Output

Returns an array of `ScenarioResult` objects. Each contains:

- `name`: Scenario identifier (e.g., `"block-cap: Block Capacity (1200 accounts)"`)
- `duration`: Measurement window duration
- `payload_size`: Bytes per item
- `throughput_tps`, `throughput_bytes_per_sec`: Write metrics (throughput tests)
- `avg_tx_per_block`, `peak_tx_per_block`: Block utilization (throughput tests)
- `avg_block_interval_ms`: Average block interval from on-chain timestamps (throughput tests)
- `onchain_timing`: Whether throughput was computed from on-chain timestamps
- `fork_detections`: Number of chain forks detected during the test
- `total_submitted`, `total_confirmed`, `total_errors`: Transaction counts
- `total_reads`, `successful_reads`, `failed_reads`: Read counts (bitswap tests)
- `reads_per_sec`, `read_bytes_per_sec`: Read throughput (bitswap tests)
- `data_verified`: Whether all fetched data matched expected content
- `inclusion_latency`, `finalization_latency`, `retrieval_latency`: p50/p95/p99/max latency stats
- `theoretical`: Computed capacity limits (weight, length, count caps and bottleneck)
- `submission_stats`: Detailed tx pool stats (stale nonces, pool-full retries, errors)
- `blocks`: Per-block data (number, tx count, payload bytes, prefill flag, on-chain timestamp, block hash, finalized status, block interval)
- `chain_limits`: Runtime constants (block weight/length limits, storage limits, weight regression)
- `environment`: Chain name, version, node role

## Security

See the [root README](../README.md#security) for security notices and responsible deployment guidance.

For Parity's security disclosure process and Bug Bounty program, visit: https://parity.io/bug-bounty

## License

Apache-2.0
