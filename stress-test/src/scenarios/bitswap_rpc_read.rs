// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: Apache-2.0

use anyhow::{Context, Result};
use jsonrpsee::{
	core::client::{ClientT, Subscription, SubscriptionClientT},
	rpc_params,
	ws_client::WsClient,
};
use serde::Deserialize;
use std::{
	collections::HashMap,
	sync::{
		atomic::{AtomicU64, Ordering},
		Arc,
	},
	time::{Duration, Instant},
};
use subxt::OnlineClient;

use super::bitswap_bulk_read::{discover_cids, DiscoveredItem, ItemSelection};
use crate::{
	client::{self, BulletinConfig},
	client_cpu::{phase_utilization, ClientCpuMeter},
	hop,
	metrics::{metrics, LatencyKind},
	report::{compute_latency_stats, ScenarioResult},
};

const GET_METHOD: &str = "bitswap_v1_get";
const STREAM_METHOD: &str = "bitswap_unstable_stream";
const UNSTREAM_METHOD: &str = "bitswap_unstable_unstream";
pub const MAX_CIDS_PER_REQUEST: usize = 64;
const STREAM_EVENT_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_ATTEMPTS: usize = 5;
const CONSECUTIVE_FAILURE_LIMIT: u32 = 10;
const ERROR_LOG_LIMIT: u64 = 5;
const BLAKE2B_256_HASHING_VARIANT: u8 = 0;

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "event")]
enum StreamEvent {
	#[serde(rename = "streamItem")]
	Item { cid: String, value: String },
	#[serde(rename = "streamItemError")]
	ItemError { cid: String, code: i32, message: String },
	#[serde(rename = "streamDone")]
	Done,
}

enum ItemRead {
	Data { byte_count: u64, latency: Duration, is_match: bool },
	Failure(String),
}

#[derive(Default)]
struct ReaderTotals {
	latencies: Vec<Duration>,
	byte_count: u64,
	failure_count: u64,
	mismatch_count: u64,
}

fn variant(batch_size: usize) -> String {
	if batch_size == 1 {
		"bitswap-rpc-read".to_string()
	} else {
		format!("bitswap-rpc-read-b{batch_size}")
	}
}

fn batch_indices(first_index: usize, batch_size: usize, item_count: usize) -> Vec<usize> {
	(0..batch_size.min(item_count))
		.map(|offset| (first_index + offset) % item_count)
		.collect()
}

fn is_content_match(item: &DiscoveredItem, data: &[u8]) -> bool {
	item.hashing_variant != BLAKE2B_256_HASHING_VARIANT ||
		client::blake2b_256(data) == item.content_hash
}

fn item_read(item: &DiscoveredItem, data_hex: &str, latency: Duration) -> ItemRead {
	match const_hex::decode(data_hex) {
		Ok(data) => ItemRead::Data {
			byte_count: data.len() as u64,
			latency,
			is_match: is_content_match(item, &data),
		},
		Err(error) => ItemRead::Failure(format!("{}: invalid hex in the reply: {error}", item.cid)),
	}
}

async fn read_single(ws: &WsClient, item: &DiscoveredItem) -> Result<Vec<ItemRead>> {
	let start = Instant::now();
	let data_hex: String = ws.request(GET_METHOD, rpc_params![item.cid.to_string()]).await?;
	Ok(vec![item_read(item, &data_hex, start.elapsed())])
}

async fn read_stream(ws: &WsClient, batch: &[&DiscoveredItem]) -> Result<Vec<ItemRead>> {
	let cids: Vec<String> = batch.iter().map(|item| item.cid.to_string()).collect();
	let mut pending: HashMap<&str, &DiscoveredItem> =
		cids.iter().map(String::as_str).zip(batch.iter().copied()).collect();
	let start = Instant::now();
	let mut subscription: Subscription<StreamEvent> =
		ws.subscribe(STREAM_METHOD, rpc_params![cids.clone()], UNSTREAM_METHOD).await?;

	let mut reads = Vec::with_capacity(batch.len());
	while !pending.is_empty() {
		let event = tokio::time::timeout(STREAM_EVENT_TIMEOUT, subscription.next()).await;
		let latency = start.elapsed();
		match event {
			Ok(Some(Ok(StreamEvent::Item { cid, value }))) =>
				if let Some(item) = pending.remove(cid.as_str()) {
					reads.push(item_read(item, &value, latency));
				},
			Ok(Some(Ok(StreamEvent::ItemError { cid, code, message }))) =>
				if pending.remove(cid.as_str()).is_some() {
					reads.push(ItemRead::Failure(format!("{cid}: {message} (code {code})")));
				},
			Ok(Some(Ok(StreamEvent::Done))) | Ok(Some(Err(_))) | Ok(None) | Err(_) => break,
		}
	}
	reads.extend(
		pending
			.keys()
			.map(|cid| ItemRead::Failure(format!("{cid}: the stream ended without this item"))),
	);
	Ok(reads)
}

async fn read_batch(
	url: &str,
	connection: &mut Option<WsClient>,
	batch: &[&DiscoveredItem],
) -> Result<Vec<ItemRead>> {
	if connection.is_none() {
		*connection = Some(client::connect_ws_retry(url, CONNECT_ATTEMPTS).await?);
	}
	let ws = connection.as_ref().expect("missing RPC client after connect");
	match batch {
		[item] => read_single(ws, item).await,
		_ => read_stream(ws, batch).await,
	}
}

#[allow(clippy::too_many_arguments)]
async fn read_blocks(
	url: String,
	items: Arc<Vec<DiscoveredItem>>,
	next_item: Arc<AtomicU64>,
	byte_total: Arc<AtomicU64>,
	target_bytes: u64,
	deadline: Option<Instant>,
	batch_size: usize,
	variant: String,
) -> ReaderTotals {
	let mut totals = ReaderTotals::default();
	let mut connection = None;
	let mut consecutive_failure_count = 0;
	loop {
		let is_complete = match deadline {
			Some(deadline) => Instant::now() >= deadline,
			None => byte_total.load(Ordering::Relaxed) >= target_bytes,
		};
		if is_complete {
			break;
		}
		if consecutive_failure_count >= CONSECUTIVE_FAILURE_LIMIT {
			tracing::warn!("[{url}] {consecutive_failure_count} consecutive failures; reader ends");
			break;
		}
		let first_index = next_item.fetch_add(batch_size as u64, Ordering::Relaxed) as usize;
		let batch: Vec<&DiscoveredItem> = batch_indices(first_index, batch_size, items.len())
			.into_iter()
			.map(|index| &items[index])
			.collect();

		let reads = match read_batch(&url, &mut connection, &batch).await {
			Ok(reads) => reads,
			Err(error) => {
				if hop::is_transport_error(&error) {
					connection = None;
				}
				batch
					.iter()
					.map(|item| ItemRead::Failure(format!("{}: {error:#}", item.cid)))
					.collect()
			},
		};

		let mut success_count = 0;
		for read in reads {
			match read {
				ItemRead::Data { byte_count, latency, is_match: true } => {
					metrics().inc_reads(&variant, true, 1, byte_count);
					metrics().observe_latency(&variant, LatencyKind::Retrieval, latency);
					byte_total.fetch_add(byte_count, Ordering::Relaxed);
					totals.byte_count += byte_count;
					totals.latencies.push(latency);
					success_count += 1;
				},
				ItemRead::Data { .. } => {
					metrics().inc_reads(&variant, false, 1, 0);
					totals.mismatch_count += 1;
					tracing::error!("[{url}] data mismatch in a reply");
				},
				ItemRead::Failure(reason) => {
					metrics().inc_reads(&variant, false, 1, 0);
					totals.failure_count += 1;
					if totals.failure_count <= ERROR_LOG_LIMIT {
						tracing::warn!("[{url}] read failure: {reason}");
					}
				},
			}
		}
		consecutive_failure_count =
			if success_count > 0 { 0 } else { consecutive_failure_count + 1 };
	}
	totals
}

#[allow(clippy::too_many_arguments)]
pub async fn run_rpc_read(
	client: &OnlineClient<BulletinConfig>,
	ws_urls: &[&str],
	target_bytes: u64,
	concurrency: usize,
	batch_size: usize,
	min_size: u32,
	max_size: u32,
	duration: Option<Duration>,
	selection: ItemSelection,
) -> Result<ScenarioResult> {
	let items = Arc::new(discover_cids(client, target_bytes, min_size, max_size, selection).await?);
	let item_count = items.len();
	let concurrency = concurrency.max(1);
	let batch_size = batch_size.clamp(1, MAX_CIDS_PER_REQUEST).min(item_count);
	let variant = variant(batch_size);
	tracing::info!(
		"Bitswap RPC read: {item_count} items, {concurrency} connection(s) over {} node(s), \
		 {batch_size} CID(s) per request ({}), {}",
		ws_urls.len(),
		if batch_size == 1 { GET_METHOD } else { STREAM_METHOD },
		match duration {
			Some(duration) => format!("for {}s", duration.as_secs()),
			None => format!("until {target_bytes} bytes"),
		}
	);

	metrics().set_variant_active(&variant, true);
	let start = Instant::now();
	let cpu_meter = ClientCpuMeter::new();
	let deadline = duration.map(|duration| start + duration);
	let next_item = Arc::new(AtomicU64::new(0));
	let byte_total = Arc::new(AtomicU64::new(0));
	let readers: Vec<_> = (0..concurrency)
		.map(|reader_index| {
			tokio::spawn(read_blocks(
				ws_urls[reader_index % ws_urls.len()].to_string(),
				items.clone(),
				next_item.clone(),
				byte_total.clone(),
				target_bytes,
				deadline,
				batch_size,
				variant.clone(),
			))
		})
		.collect();

	let mut latencies = Vec::new();
	let mut byte_count = 0;
	let mut failure_count = 0;
	let mut mismatch_count = 0;
	let mut join_error = None;
	for reader in readers {
		match reader.await {
			Ok(totals) => {
				latencies.extend(totals.latencies);
				byte_count += totals.byte_count;
				failure_count += totals.failure_count;
				mismatch_count += totals.mismatch_count;
			},
			Err(error) => join_error = Some(error),
		}
	}
	let wall_time = start.elapsed();
	let cpu_time = cpu_meter.cpu_time();
	metrics().set_variant_active(&variant, false);
	if let Some(error) = join_error {
		return Err(error).context("a Bitswap RPC reader task failed");
	}

	let read_count = latencies.len() as u64;
	let seconds = wall_time.as_secs_f64().max(f64::MIN_POSITIVE);
	tracing::info!(
		"Bitswap RPC read: {read_count} reads, {} failures, {} mismatches, {:.2} MiB/s in {:.1}s",
		failure_count,
		mismatch_count,
		byte_count as f64 / seconds / (1024.0 * 1024.0),
		wall_time.as_secs_f64(),
	);

	Ok(ScenarioResult {
		name: format!(
			"Bitswap RPC read ({item_count} unique CIDs, {} MiB, connections={concurrency}, \
			 batch={batch_size})",
			byte_count / (1024 * 1024)
		),
		variant,
		duration: wall_time,
		payload_size: byte_count.checked_div(read_count).unwrap_or(0) as usize,
		total_errors: failure_count + mismatch_count,
		retrieval_latency: compute_latency_stats(&mut latencies),
		total_reads: Some(read_count + failure_count + mismatch_count),
		successful_reads: Some(read_count),
		failed_reads: Some(failure_count + mismatch_count),
		reads_per_sec: Some(read_count as f64 / seconds),
		read_bytes_per_sec: Some(byte_count as f64 / seconds),
		data_verified: Some(mismatch_count == 0),
		read_client_cpu_utilization: Some(phase_utilization("read", cpu_time, wall_time)),
		..Default::default()
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn stream_event_wire_format() {
		let events: Vec<StreamEvent> = [
			r#"{"event":"streamItem","cid":"bafk1","value":"0x0102"}"#,
			r#"{"event":"streamItemError","cid":"bafk2","code":-32810,"message":"not found"}"#,
			r#"{"event":"streamDone"}"#,
		]
		.iter()
		.map(|json| serde_json::from_str(json).expect("invalid stream event"))
		.collect();

		assert_eq!(
			events,
			vec![
				StreamEvent::Item { cid: "bafk1".into(), value: "0x0102".into() },
				StreamEvent::ItemError {
					cid: "bafk2".into(),
					code: -32810,
					message: "not found".into()
				},
				StreamEvent::Done,
			],
			"these are the three event shapes of the node's bitswap_unstable_stream \
			 subscription; an event that does not parse counts as a read failure"
		);
	}

	#[test]
	fn distinct_batch_items() {
		assert_eq!(
			batch_indices(6, 4, 8),
			vec![6, 7, 0, 1],
			"a batch continues at the start of the item list after the last item"
		);
		assert_eq!(
			batch_indices(5, 64, 3),
			vec![2, 0, 1],
			"a batch must not contain an item twice, because the node rejects a request with \
			 duplicate CIDs"
		);
	}

	#[test]
	fn batch_variant_label() {
		assert_eq!(
			(variant(1), variant(16)),
			("bitswap-rpc-read".to_string(), "bitswap-rpc-read-b16".to_string()),
			"runs with different batch sizes use different RPC methods and must be separate \
			 series"
		);
	}
}
