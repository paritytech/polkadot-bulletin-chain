// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: Apache-2.0

use anyhow::Result;
use jsonrpsee::ws_client::WsClient;
use rand::{rngs::StdRng, RngCore, SeedableRng};
use std::{
	sync::{
		atomic::{AtomicBool, AtomicUsize, Ordering},
		Arc,
	},
	time::{Duration, Instant},
};
use subxt_signer::sr25519::Keypair;
use tokio::{
	sync::{Barrier, Semaphore},
	task::JoinHandle,
};

use super::hop::{
	classify_submit_error, format_payload_label, next_live_submitter, SubmitFailure,
	CONNECT_ATTEMPTS,
};
use crate::{
	client,
	client_cpu::{phase_utilization, ClientCpuMeter},
	hop::{self, RecipientKeypair},
	metrics::{metrics, LatencyKind, OUTCOME_ACCEPTED},
	report::{self, ScenarioResult},
};

const WRITER_ERROR_LIMIT: u64 = 10;
const VERIFICATION_QUEUE_BYTES: usize = 512 * 1024 * 1024;
const ERROR_LOG_LIMIT: u64 = 5;
const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(1);

struct PoolEntry {
	hash: [u8; 32],
	recipient: RecipientKeypair,
	node_index: usize,
}

#[derive(Default)]
struct WriterFill {
	entries: Vec<PoolEntry>,
	latencies: Vec<Duration>,
	error_count: u64,
}

#[derive(Default)]
struct ClaimTotals {
	latencies: Vec<Duration>,
	byte_count: u64,
	failure_count: u64,
	verifications: Vec<JoinHandle<bool>>,
}

enum NodeConnection {
	Absent,
	Open(WsClient),
	Unreachable,
}

struct NodeConnections {
	urls: Arc<Vec<String>>,
	connections: Vec<NodeConnection>,
}

impl NodeConnections {
	async fn open(urls: Arc<Vec<String>>) -> Self {
		let mut node_connections =
			Self { connections: urls.iter().map(|_| NodeConnection::Absent).collect(), urls };
		for node_index in 0..node_connections.urls.len() {
			let _ = node_connections.client(node_index).await;
		}
		node_connections
	}

	async fn client(&mut self, node_index: usize) -> Result<&WsClient> {
		let url = &self.urls[node_index];
		if matches!(self.connections[node_index], NodeConnection::Absent) {
			self.connections[node_index] =
				match client::connect_ws_retry(url, CONNECT_ATTEMPTS).await {
					Ok(ws) => NodeConnection::Open(ws),
					Err(error) => {
						tracing::warn!("{error:#}");
						NodeConnection::Unreachable
					},
				};
		}
		match &self.connections[node_index] {
			NodeConnection::Open(ws) => Ok(ws),
			_ => anyhow::bail!("node {url} is unreachable"),
		}
	}

	fn disconnect(&mut self, node_index: usize) {
		self.connections[node_index] = NodeConnection::Absent;
	}
}

fn item_split(item_count: usize, part_count: usize) -> Vec<usize> {
	(0..part_count)
		.map(|part_index| {
			item_count / part_count + usize::from(part_index < item_count % part_count)
		})
		.collect()
}

fn writer_count(writers: Option<usize>, node_count: usize, submitter_count: usize) -> usize {
	writers.unwrap_or(node_count.max(submitter_count)).max(1)
}

fn random_payload(generator: &mut StdRng, size: usize) -> Vec<u8> {
	let mut payload = vec![0u8; size];
	generator.fill_bytes(&mut payload);
	payload
}

fn interleave<T>(lists: Vec<Vec<T>>) -> Vec<T> {
	let mut iterators: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
	let mut output = Vec::new();
	loop {
		let previous_length = output.len();
		for iterator in &mut iterators {
			output.extend(iterator.next());
		}
		if output.len() == previous_length {
			return output;
		}
	}
}

fn rate_per_second(amount: u64, duration: Duration) -> f64 {
	let seconds = duration.as_secs_f64();
	if seconds > 0.0 {
		amount as f64 / seconds
	} else {
		0.0
	}
}

#[allow(clippy::too_many_arguments)]
async fn fill_pool(
	url: String,
	node_index: usize,
	writer_index: usize,
	item_count: usize,
	payload_size: usize,
	submitters: Vec<Keypair>,
	variant: String,
	cancel: Arc<AtomicBool>,
) -> WriterFill {
	let mut fill = WriterFill::default();
	let mut ws = match client::connect_ws_retry(&url, CONNECT_ATTEMPTS).await {
		Ok(ws) => ws,
		Err(error) => {
			tracing::error!("[{url}] fill: {error:#}");
			fill.error_count += 1;
			return fill;
		},
	};

	let mut without_quota = vec![false; submitters.len()];
	let mut submitter_index = writer_index % submitters.len();
	let mut rate_limit_streak = 0;
	let mut item_index = 0;
	let mut retry: Option<(Vec<u8>, RecipientKeypair)> = None;
	let mut generator = StdRng::from_entropy();

	while item_index < item_count && !cancel.load(Ordering::Relaxed) {
		let (data, recipient) = retry.take().unwrap_or_else(|| {
			(random_payload(&mut generator, payload_size), RecipientKeypair::generate())
		});
		let submit = hop::hop_submit(
			&ws,
			&data,
			std::slice::from_ref(&recipient),
			&submitters[submitter_index],
		)
		.await;

		let error = match submit {
			Ok((hash, _, latency)) => {
				metrics().inc_hop_submit(&variant, OUTCOME_ACCEPTED, payload_size as u64);
				metrics().observe_latency(&variant, LatencyKind::Inclusion, latency);
				fill.entries.push(PoolEntry { hash, recipient, node_index });
				fill.latencies.push(latency);
				rate_limit_streak = 0;
				item_index += 1;
				continue;
			},
			Err(error) => error,
		};

		retry = Some((data, recipient));
		let failure = classify_submit_error(&error);
		metrics().inc_hop_submit(&variant, failure.outcome_label(), 0);
		let entry_count = fill.entries.len();
		match failure {
			SubmitFailure::PoolFull => {
				tracing::warn!(
					"[{url}] pool full after {entry_count} of {item_count} entries; the read \
					 phase uses the entries in the pool"
				);
				break;
			},
			SubmitFailure::RateLimited => {
				rate_limit_streak += 1;
				if let Some(next) = next_live_submitter(&without_quota, submitter_index) {
					submitter_index = next;
				}
				let account_count = without_quota.iter().filter(|exhausted| !**exhausted).count();
				if rate_limit_streak >= account_count {
					rate_limit_streak = 0;
					tokio::time::sleep(RATE_LIMIT_PAUSE).await;
				}
			},
			SubmitFailure::QuotaExceeded => {
				without_quota[submitter_index] = true;
				match next_live_submitter(&without_quota, submitter_index) {
					Some(next) => submitter_index = next,
					None => {
						tracing::warn!(
							"[{url}] all {} submitter account(s) are at the byte quota after \
							 {entry_count} of {item_count} entries; increase --hop-submitters",
							submitters.len()
						);
						break;
					},
				}
			},
			SubmitFailure::Transport => {
				tracing::warn!("[{url}] connection failure after {entry_count} entries: {error}");
				match client::connect_ws_retry(&url, CONNECT_ATTEMPTS).await {
					Ok(fresh) => ws = fresh,
					Err(error) => {
						tracing::error!("[{url}] fill: {error:#}");
						fill.error_count += 1;
						break;
					},
				}
			},
			SubmitFailure::Other => {
				fill.error_count += 1;
				item_index += 1;
				if fill.error_count <= ERROR_LOG_LIMIT {
					tracing::warn!("[{url}] submit error: {error}");
				}
				retry = None;
				if fill.error_count > WRITER_ERROR_LIMIT {
					tracing::error!(
						"[{url}] writer {writer_index}: more than {WRITER_ERROR_LIMIT} submit \
						 errors; this writer ends"
					);
					break;
				}
			},
		}
	}
	fill
}

async fn claim_entries(
	entries: &[PoolEntry],
	next_entry: &AtomicUsize,
	connections: &mut NodeConnections,
	verification_permits: &Arc<Semaphore>,
	variant: &str,
	cancel: &AtomicBool,
) -> ClaimTotals {
	let mut totals = ClaimTotals::default();
	while !cancel.load(Ordering::Relaxed) {
		let Some(entry) = entries.get(next_entry.fetch_add(1, Ordering::Relaxed)) else { break };
		let claim = match connections.client(entry.node_index).await {
			Ok(ws) => hop::hop_claim(ws, &entry.hash, &entry.recipient).await,
			Err(error) => Err(error),
		};
		match claim {
			Ok((data, latency)) => {
				metrics().inc_reads(variant, true, 1, data.len() as u64);
				metrics().observe_latency(variant, LatencyKind::Retrieval, latency);
				totals.byte_count += data.len() as u64;
				totals.latencies.push(latency);
				let permit = verification_permits
					.clone()
					.acquire_owned()
					.await
					.expect("closed verification semaphore");
				let hash = entry.hash;
				totals.verifications.push(tokio::task::spawn_blocking(move || {
					let is_match = client::blake2b_256(&data) == hash;
					drop(permit);
					if !is_match {
						tracing::error!("claim data mismatch for hash 0x{}", hex::encode(hash));
					}
					is_match
				}));
			},
			Err(error) => {
				metrics().inc_reads(variant, false, 1, 0);
				totals.failure_count += 1;
				if totals.failure_count <= ERROR_LOG_LIMIT {
					tracing::warn!("claim error: {error:#}");
				}
				if hop::is_transport_error(&error) {
					connections.disconnect(entry.node_index);
				}
			},
		}
	}
	totals
}

async fn ack_entries(
	entries: &[PoolEntry],
	next_entry: &AtomicUsize,
	connections: &mut NodeConnections,
	variant: &str,
	cancel: &AtomicBool,
) -> u64 {
	let mut failure_count = 0;
	while !cancel.load(Ordering::Relaxed) {
		let Some(entry) = entries.get(next_entry.fetch_add(1, Ordering::Relaxed)) else { break };
		let ack = match connections.client(entry.node_index).await {
			Ok(ws) => hop::hop_ack(ws, &entry.hash, &entry.recipient).await,
			Err(error) => Err(error),
		};
		metrics().inc_hop_ack(variant, ack.is_ok());
		if let Err(error) = ack {
			failure_count += 1;
			if failure_count <= ERROR_LOG_LIMIT {
				tracing::warn!("ack error: {error:#}");
			}
			if hop::is_transport_error(&error) {
				connections.disconnect(entry.node_index);
			}
		}
	}
	failure_count
}

#[allow(clippy::too_many_arguments)]
pub async fn run_read_throughput(
	ws_urls: &[&str],
	items: u32,
	payload_size: usize,
	writers: Option<usize>,
	concurrency: usize,
	duration: Option<Duration>,
	submitters: &[Keypair],
	results: &mut Vec<ScenarioResult>,
	on_result: &dyn Fn(&mut Vec<ScenarioResult>),
	cancel: &Arc<AtomicBool>,
) -> Result<()> {
	let writer_count = writer_count(writers, ws_urls.len(), submitters.len());
	let concurrency = concurrency.max(1);
	let variant = format!("hop-read-w{writer_count}-c{concurrency}");
	tracing::info!(
		"Read throughput: {writer_count} parallel writer(s) fill {items} x {payload_size} bytes \
		 on {} node(s) with {} submitter account(s), then {concurrency} parallel reader(s) \
		 claim; {}",
		ws_urls.len(),
		submitters.len(),
		match duration {
			Some(duration) => format!("cycles repeat for {}s", duration.as_secs()),
			None => "one cycle".to_string(),
		}
	);
	if writer_count < ws_urls.len() {
		tracing::warn!(
			"{writer_count} writer(s) for {} node(s): the nodes after the first {writer_count} do \
			 not get entries",
			ws_urls.len()
		);
	}
	let urls: Arc<Vec<String>> = Arc::new(ws_urls.iter().map(|url| url.to_string()).collect());
	let start = Instant::now();

	metrics().set_variant_active(&variant, true);
	let mut totals = CycleTotals::default();
	let outcome = loop {
		let cycle = run_cycle(
			&urls,
			items,
			payload_size,
			writer_count,
			concurrency,
			submitters,
			&variant,
			cancel,
		)
		.await;
		match cycle {
			Ok(cycle) => {
				let is_empty_cycle = cycle.entry_count == 0;
				totals.add(cycle);
				let is_time_left = duration.is_some_and(|duration| start.elapsed() < duration);
				if is_empty_cycle || !is_time_left || cancel.load(Ordering::Relaxed) {
					break Ok(());
				}
			},
			Err(error) => break Err(error),
		}
	};
	metrics().set_variant_active(&variant, false);
	outcome?;
	tracing::info!(
		"Read throughput: {} cycle(s) in {:.1}s",
		totals.cycle_count,
		start.elapsed().as_secs_f64()
	);
	anyhow::ensure!(
		totals.entry_count > 0,
		"HOP read-throughput: the fill phase did not add entries"
	);

	results.push(scenario_result(
		totals,
		&variant,
		payload_size,
		writer_count,
		concurrency,
		start.elapsed(),
	));
	on_result(results);
	Ok(())
}

#[derive(Default)]
struct CycleTotals {
	cycle_count: u64,
	entry_count: u64,
	pool_byte_count: u64,
	fill_duration: Duration,
	fill_cpu_time: Duration,
	fill_error_count: u64,
	submit_latencies: Vec<Duration>,
	claim_byte_count: u64,
	claim_duration: Duration,
	claim_cpu_time: Duration,
	claim_failure_count: u64,
	claim_latencies: Vec<Duration>,
	mismatch_count: u64,
	ack_failure_count: u64,
}

impl CycleTotals {
	fn add(&mut self, cycle: CycleTotals) {
		self.cycle_count += cycle.cycle_count;
		self.entry_count += cycle.entry_count;
		self.pool_byte_count += cycle.pool_byte_count;
		self.fill_duration += cycle.fill_duration;
		self.fill_cpu_time += cycle.fill_cpu_time;
		self.fill_error_count += cycle.fill_error_count;
		self.submit_latencies.extend(cycle.submit_latencies);
		self.claim_byte_count += cycle.claim_byte_count;
		self.claim_duration += cycle.claim_duration;
		self.claim_cpu_time += cycle.claim_cpu_time;
		self.claim_failure_count += cycle.claim_failure_count;
		self.claim_latencies.extend(cycle.claim_latencies);
		self.mismatch_count += cycle.mismatch_count;
		self.ack_failure_count += cycle.ack_failure_count;
	}
}

fn scenario_result(
	mut totals: CycleTotals,
	variant: &str,
	payload_size: usize,
	writer_count: usize,
	concurrency: usize,
	run_duration: Duration,
) -> ScenarioResult {
	let claim_count = totals.claim_latencies.len() as u64;
	ScenarioResult {
		name: format!(
			"HOP read-throughput {} w{writer_count} c{concurrency}",
			format_payload_label(payload_size)
		),
		variant: variant.to_string(),
		duration: run_duration,
		total_submitted: totals.entry_count,
		total_confirmed: claim_count - totals.mismatch_count,
		total_errors: totals.fill_error_count +
			totals.claim_failure_count +
			totals.mismatch_count +
			totals.ack_failure_count,
		write_client_cpu_utilization: Some(phase_utilization(
			"fill",
			totals.fill_cpu_time,
			totals.fill_duration,
		)),
		read_client_cpu_utilization: Some(phase_utilization(
			"claim",
			totals.claim_cpu_time,
			totals.claim_duration,
		)),
		payload_size,
		throughput_tps: rate_per_second(totals.entry_count, totals.fill_duration),
		throughput_bytes_per_sec: rate_per_second(totals.pool_byte_count, totals.fill_duration),
		total_reads: Some(totals.entry_count),
		successful_reads: Some(claim_count - totals.mismatch_count),
		failed_reads: Some(totals.claim_failure_count + totals.mismatch_count),
		reads_per_sec: Some(rate_per_second(claim_count, totals.claim_duration)),
		read_bytes_per_sec: Some(rate_per_second(totals.claim_byte_count, totals.claim_duration)),
		data_verified: Some(totals.mismatch_count == 0),
		inclusion_latency: report::compute_latency_stats(&mut totals.submit_latencies),
		retrieval_latency: report::compute_latency_stats(&mut totals.claim_latencies),
		..Default::default()
	}
}

#[allow(clippy::too_many_arguments)]
async fn run_cycle(
	urls: &Arc<Vec<String>>,
	items: u32,
	payload_size: usize,
	writer_count: usize,
	concurrency: usize,
	submitters: &[Keypair],
	variant: &str,
	cancel: &Arc<AtomicBool>,
) -> Result<CycleTotals> {
	let fill_start = Instant::now();
	let write_cpu_meter = ClientCpuMeter::new();

	let fill_tasks: Vec<_> = item_split(items as usize, writer_count)
		.into_iter()
		.enumerate()
		.map(|(writer_index, item_count)| {
			let node_index = writer_index % urls.len();
			tokio::spawn(fill_pool(
				urls[node_index].clone(),
				node_index,
				writer_index,
				item_count,
				payload_size,
				submitters.to_vec(),
				variant.to_string(),
				cancel.clone(),
			))
		})
		.collect();
	let mut writer_entries = Vec::new();
	let mut submit_latencies = Vec::new();
	let mut error_count = 0;
	for task in fill_tasks {
		let fill = task.await?;
		writer_entries.push(fill.entries);
		submit_latencies.extend(fill.latencies);
		error_count += fill.error_count;
	}
	let fill_duration = fill_start.elapsed();
	let fill_cpu_time = write_cpu_meter.cpu_time();

	let entries = Arc::new(interleave(writer_entries));
	if entries.is_empty() {
		tracing::warn!("Fill phase: the nodes did not accept entries; the run ends");
		return Ok(CycleTotals { fill_error_count: error_count, ..Default::default() });
	}
	let entry_count = entries.len() as u64;
	let pool_byte_count = entry_count * payload_size as u64;
	let write_bytes_per_sec = rate_per_second(pool_byte_count, fill_duration);
	tracing::info!(
		"Fill phase: {entry_count} entries, {pool_byte_count} bytes in {:.1}s ({:.2} MiB/s, \
		 {writer_count} writer(s))",
		fill_duration.as_secs_f64(),
		write_bytes_per_sec / (1024.0 * 1024.0),
	);

	let barrier = Arc::new(Barrier::new(concurrency + 1));
	let next_entry = Arc::new(AtomicUsize::new(0));
	let verification_permits =
		Arc::new(Semaphore::new((VERIFICATION_QUEUE_BYTES / payload_size.max(1)).max(concurrency)));
	let claim_tasks: Vec<_> = (0..concurrency)
		.map(|_| {
			let (urls, entries, next_entry) = (urls.clone(), entries.clone(), next_entry.clone());
			let (barrier, cancel, variant) = (barrier.clone(), cancel.clone(), variant.to_string());
			let verification_permits = verification_permits.clone();
			tokio::spawn(async move {
				let mut connections = NodeConnections::open(urls).await;
				barrier.wait().await;
				let totals = claim_entries(
					&entries,
					&next_entry,
					&mut connections,
					&verification_permits,
					&variant,
					&cancel,
				)
				.await;
				(totals, connections)
			})
		})
		.collect();
	barrier.wait().await;
	let claim_start = Instant::now();
	let read_cpu_meter = ClientCpuMeter::new();
	let mut claim_latencies = Vec::new();
	let mut claim_byte_count = 0;
	let mut claim_failure_count = 0;
	let mut verifications = Vec::new();
	let mut reader_connections = Vec::new();
	for task in claim_tasks {
		let (totals, connections) = task.await?;
		claim_latencies.extend(totals.latencies);
		claim_byte_count += totals.byte_count;
		claim_failure_count += totals.failure_count;
		verifications.extend(totals.verifications);
		reader_connections.push(connections);
	}
	let claim_duration = claim_start.elapsed();
	let claim_cpu_time = read_cpu_meter.cpu_time();
	let mut mismatch_count = 0;
	for verification in verifications {
		if !verification.await? {
			mismatch_count += 1;
			metrics().inc_reads(variant, false, 1, 0);
		}
	}
	let claim_count = claim_latencies.len() as u64;
	let read_bytes_per_sec = rate_per_second(claim_byte_count, claim_duration);
	tracing::info!(
		"Claim phase: {claim_count}/{entry_count} entries, {claim_byte_count} bytes in {:.1}s \
		 ({:.2} MiB/s, {concurrency} reader(s))",
		claim_duration.as_secs_f64(),
		read_bytes_per_sec / (1024.0 * 1024.0),
	);

	let next_entry = Arc::new(AtomicUsize::new(0));
	let ack_tasks: Vec<_> = reader_connections
		.into_iter()
		.map(|mut connections| {
			let (entries, next_entry) = (entries.clone(), next_entry.clone());
			let (cancel, variant) = (cancel.clone(), variant.to_string());
			tokio::spawn(async move {
				ack_entries(&entries, &next_entry, &mut connections, &variant, &cancel).await
			})
		})
		.collect();
	let mut ack_failure_count = 0;
	for task in ack_tasks {
		ack_failure_count += task.await?;
	}
	if ack_failure_count > 0 {
		tracing::warn!("Ack phase: {ack_failure_count} of {entry_count} acks failed");
	}

	Ok(CycleTotals {
		cycle_count: 1,
		entry_count,
		pool_byte_count,
		fill_duration,
		fill_cpu_time,
		fill_error_count: error_count,
		submit_latencies,
		claim_byte_count,
		claim_duration,
		claim_cpu_time,
		claim_failure_count,
		claim_latencies,
		mismatch_count,
		ack_failure_count,
	})
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn cycle_total_rates() {
		let cycle = |fill_secs: u64, claim_secs: u64| CycleTotals {
			cycle_count: 1,
			entry_count: 100,
			pool_byte_count: 100_000_000,
			fill_duration: Duration::from_secs(fill_secs),
			claim_byte_count: 100_000_000,
			claim_duration: Duration::from_secs(claim_secs),
			claim_latencies: vec![Duration::from_millis(5); 100],
			..Default::default()
		};
		let mut totals = CycleTotals::default();
		totals.add(cycle(2, 1));
		totals.add(cycle(3, 1));

		let result =
			scenario_result(totals, "hop-read-w4-c8", 1_000_000, 4, 8, Duration::from_secs(60));

		assert_eq!(
			(result.total_submitted, result.successful_reads),
			(200, Some(200)),
			"a run with --duration must report the entries of all cycles"
		);
		assert_eq!(
			result.throughput_bytes_per_sec, 40_000_000.0,
			"write throughput is all bytes over the fill phases only (5 s); the claim and ack \
			 phases and the 60 s run duration must not lower it"
		);
		assert_eq!(
			result.read_bytes_per_sec,
			Some(100_000_000.0),
			"read throughput is all bytes over the claim phases only (2 s)"
		);
	}

	#[test]
	fn writer_item_split() {
		assert_eq!(
			item_split(10, 3),
			vec![4, 3, 3],
			"the fill phase must submit exactly --items entries over all writers"
		);
		assert_eq!(
			item_split(2, 3),
			vec![1, 1, 0],
			"fewer items than writers must not submit more than --items entries"
		);
	}

	#[test]
	fn default_writer_count() {
		assert_eq!(
			writer_count(None, 8, 48),
			48,
			"every submitter account must write in parallel, because rate limits and byte \
			 quotas apply per account"
		);
		assert_eq!(
			writer_count(None, 8, 1),
			8,
			"every node must receive entries, or the read phase does not load all nodes"
		);
		assert_eq!(writer_count(Some(3), 8, 48), 3, "--writers must override the default");
		assert_eq!(writer_count(Some(0), 8, 48), 1, "a run needs at least one writer");
	}

	#[test]
	fn payload_randomness() {
		let size = 1024 * 1024;
		let payload = random_payload(&mut StdRng::from_entropy(), size);
		assert_ne!(
			payload,
			random_payload(&mut StdRng::from_entropy(), size),
			"a repeat payload has the same content hash, so the pool rejects it as a duplicate \
			 and loop mode measures nothing"
		);

		let mut byte_counts = [0u64; 256];
		for byte in &payload {
			byte_counts[*byte as usize] += 1;
		}
		let entropy_bits: f64 = byte_counts
			.iter()
			.filter(|count| **count > 0)
			.map(|count| {
				let probability = *count as f64 / size as f64;
				-probability * probability.log2()
			})
			.sum();
		assert!(
			entropy_bits > 7.99,
			"compressible payloads make the transfer smaller than the payload, which inflates \
			 the throughput result; byte entropy is {entropy_bits} bits"
		);
	}

	#[test]
	fn node_interleave() {
		assert_eq!(
			interleave(vec![vec!["a1", "a2", "a3"], vec!["b1"], vec![]]),
			vec!["a1", "b1", "a2", "a3"],
			"readers take entries in list order, so consecutive entries must alternate between \
			 nodes for the read load to reach all nodes at the same time, without entry loss"
		);
	}
}
