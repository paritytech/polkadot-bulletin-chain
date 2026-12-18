// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: Apache-2.0

use anyhow::{anyhow, Result};
use std::time::Duration;
use subxt::{
	dynamic::{tx, Value},
	ext::scale_value::value,
	OnlineClient,
};
use subxt_signer::sr25519::Keypair;

use crate::{
	accounts::NonceTracker,
	client::{BulletinConfig, BulletinExtrinsicParamsBuilder},
	store::wait_for_in_best_block,
};

/// Maximum accounts per `Utility::batch_all` authorize call (block weight).
///
/// Kept **moderately small** on purpose: smaller batches mean more frequent authorize extrinsics,
/// so accounts become usable on-chain sooner and store submitters are less likely to run out of
/// authorized signers while blocks still have capacity.
pub const AUTHORIZE_BATCH_SIZE: usize = 2048;
const AUTHORIZE_TIMEOUT_SECS: u64 = 60;
const MAX_NONCE_RETRIES: u32 = 10;

/// Authorize a single batch of accounts (at most `AUTHORIZE_BATCH_SIZE` recommended).
///
/// Same semantics as one iteration inside [`authorize_accounts`]: waits for inclusion
/// in a best block and retries on nonce errors.
pub async fn authorize_account_batch(
	client: &OnlineClient<BulletinConfig>,
	authorizer: &Keypair,
	nonce_tracker: &NonceTracker,
	accounts: &[subxt::utils::AccountId32],
	transactions_per_account: u32,
	bytes_per_account: u64,
) -> Result<()> {
	if accounts.is_empty() {
		return Ok(());
	}

	let authorizer_id = authorizer.public_key().to_account_id();
	let mut attempts = 0u32;
	loop {
		let call = build_authorize_call(accounts, transactions_per_account, bytes_per_account);

		let nonce = nonce_tracker.next_nonce(&authorizer_id);
		let params = BulletinExtrinsicParamsBuilder::new().nonce(nonce).build();

		tracing::info!("Authorizing batch of {} accounts (nonce={})", accounts.len(), nonce);

		let result = tokio::time::timeout(Duration::from_secs(AUTHORIZE_TIMEOUT_SECS), async {
			let progress =
				client.tx().sign_and_submit_then_watch(&call, authorizer, params).await?;
			let (block_hash, _events) = wait_for_in_best_block(progress).await?;
			Ok::<_, anyhow::Error>(block_hash)
		})
		.await;

		match result {
			Ok(Ok(block_hash)) => {
				tracing::info!(
					"Batch of {} accounts included in best block {block_hash:?}",
					accounts.len()
				);
				return Ok(());
			},
			Ok(Err(e))
				if attempts < MAX_NONCE_RETRIES &&
					(is_nonce_error(&e) ||
						has_stale_nonce(client, &authorizer_id, nonce, &e).await) =>
			{
				attempts += 1;
				tracing::warn!(
					"Authorization failed (attempt {attempts}/{MAX_NONCE_RETRIES}), \
					 waiting for block then refreshing nonce: {e}"
				);
				tokio::time::sleep(Duration::from_secs(6)).await;
				nonce_tracker.refresh(client, &authorizer_id).await?;
				tracing::info!("Nonce refreshed from chain after retry delay");
			},
			Ok(Err(e)) => return Err(e),
			Err(_) => return Err(anyhow!("authorize_account_batch timed out")),
		}
	}
}

/// Authorize multiple accounts for transaction storage.
///
/// The signer must be a member of the runtime's `Authorizer` origin (e.g. Alice
/// is in `TestAccounts` on the bulletin-westend runtime).
/// No sudo wrapping is needed — `authorize_account` is called directly.
///
/// Splits into batches of AUTHORIZE_BATCH_SIZE to stay within block weight limits.
/// Waits for each batch to appear in a best block (not finalization) before
/// submitting the next batch.
///
/// On nonce/invalid-transaction errors (common on live networks where the authorizer
/// account may be used concurrently), refreshes the nonce from chain and retries.
pub async fn authorize_accounts(
	client: &OnlineClient<BulletinConfig>,
	authorizer: &Keypair,
	nonce_tracker: &NonceTracker,
	accounts: &[subxt::utils::AccountId32],
	transactions_per_account: u32,
	bytes_per_account: u64,
) -> Result<()> {
	for batch in accounts.chunks(AUTHORIZE_BATCH_SIZE) {
		authorize_account_batch(
			client,
			authorizer,
			nonce_tracker,
			batch,
			transactions_per_account,
			bytes_per_account,
		)
		.await?;
	}

	Ok(())
}

fn build_authorize_call(
	batch: &[subxt::utils::AccountId32],
	transactions_per_account: u32,
	bytes_per_account: u64,
) -> subxt::tx::DefaultPayload<subxt::ext::scale_value::Composite<()>> {
	let authorize_calls: Vec<Value> = batch
		.iter()
		.map(|account| {
			value! {
				TransactionStorage(authorize_account {
					who: Value::from_bytes(account.0),
					transactions: transactions_per_account,
					bytes: bytes_per_account,
				})
			}
		})
		.collect();

	if authorize_calls.len() == 1 {
		tx(
			"TransactionStorage",
			"authorize_account",
			vec![
				Value::from_bytes(batch[0].0),
				Value::u128(transactions_per_account as u128),
				Value::u128(bytes_per_account as u128),
			],
		)
	} else {
		let items = Value::unnamed_composite(authorize_calls);
		tx("Utility", "batch_all", vec![items])
	}
}

/// True only for errors where refreshing the account nonce and resubmitting can help.
///
/// Do **not** match the substring `"invalid"` — every `Invalid Transaction (1010)` would qualify,
/// including bad signer, oversized batch, payment, and exhausts-resources.
fn is_nonce_error(e: &anyhow::Error) -> bool {
	let msg = format!("{e:#}").to_lowercase();
	msg.contains("stale") ||
		msg.contains("future") ||
		msg.contains("outdated") ||
		msg.contains("priority is too low") ||
		msg.contains("nonce too low") ||
		msg.contains("nonce too high") ||
		msg.contains("transaction is outdated") ||
		msg.contains("(1014)") ||
		(msg.contains("1010") && (msg.contains("stale") || msg.contains("future")))
}

fn is_stale_nonce_rejection(error_text: &str, transaction_nonce: u64, chain_nonce: u64) -> bool {
	error_text.contains("(1010)") && chain_nonce > transaction_nonce
}

async fn has_stale_nonce(
	client: &OnlineClient<BulletinConfig>,
	account_id: &subxt::utils::AccountId32,
	transaction_nonce: u64,
	error: &anyhow::Error,
) -> bool {
	match crate::client::best_block_account_nonce(client, account_id).await {
		Ok(chain_nonce) =>
			is_stale_nonce_rejection(&format!("{error:#}"), transaction_nonce, chain_nonce),
		Err(nonce_error) => {
			tracing::warn!("{nonce_error:#}");
			false
		},
	}
}

const AUTHORIZATION_MARGIN_BLOCKS: u64 = 1200;

fn has_authorization(runtime_api_response: &[u8], best_block_number: u64) -> bool {
	use subxt::ext::codec::Decode;
	matches!(
		Option::<u32>::decode(&mut &runtime_api_response[..]),
		Ok(Some(expiry_block))
			if u64::from(expiry_block) > best_block_number + AUTHORIZATION_MARGIN_BLOCKS
	)
}

pub async fn accounts_without_authorization(
	client: &OnlineClient<BulletinConfig>,
	accounts: &[subxt::utils::AccountId32],
) -> Result<Vec<subxt::utils::AccountId32>> {
	let best_block = crate::client::best_block(client).await?;
	let runtime_api = client.runtime_api().at(best_block.hash);
	let mut output = Vec::new();
	for account in accounts {
		let response = runtime_api
			.call_raw(
				"BulletinTransactionStorageApi_account_authorization",
				Some(account.0.as_slice()),
			)
			.await;
		match response {
			Ok(response) if has_authorization(&response, best_block.number) => {},
			Ok(_) => output.push(account.clone()),
			Err(error) => {
				tracing::debug!("account authorization query for {account} failed: {error}");
				output.push(account.clone());
			},
		}
	}
	Ok(output)
}

#[cfg(test)]
mod tests {
	use super::*;
	use subxt::ext::codec::Encode;

	fn runtime_api_response(expiry_block: Option<u32>) -> Vec<u8> {
		expiry_block
			.map(|expiry_block| (expiry_block, 1024u64, 0u64, 0u64, 10u32, 0u32))
			.encode()
	}

	#[test]
	fn stale_nonce_rejection() {
		let rejection = "RPC error: User error: Invalid Transaction (1010)";
		assert!(
			is_stale_nonce_rejection(rejection, 4, 5),
			"the node gives no reason with code 1010; a chain nonce above the nonce of the \
			 transaction shows that another run or instance used it, so a retry with the new \
			 nonce succeeds"
		);
		assert!(
			!is_stale_nonce_rejection(rejection, 5, 5),
			"with an unchanged chain nonce the rejection has another cause (signature, \
			 payment, size), and a retry repeats the same failure"
		);
		assert!(
			!is_stale_nonce_rejection("connection closed", 4, 5),
			"only a transaction validity rejection is a nonce candidate"
		);
		assert!(
			is_nonce_error(&anyhow!("RPC error: User error: Priority is too low (1014)")),
			"code 1014 means the pool contains a transaction with the same nonce, which \
			 occurs when two instances use one authorizer at the same time"
		);
	}

	#[test]
	fn authorization_expiry_check() {
		let best_block_number = 5000;
		assert!(
			has_authorization(&runtime_api_response(Some(100_000)), best_block_number),
			"an account with a long authorization must not get a new authorize transaction, \
			 which costs a block and fails on a stale authorizer nonce"
		);
		assert!(
			!has_authorization(&runtime_api_response(None), best_block_number),
			"an account without an authorization must get one, or the node rejects its \
			 submits"
		);
		assert!(
			!has_authorization(&runtime_api_response(Some(5100)), best_block_number),
			"an authorization that expires during the run must get a refresh before the run"
		);
		assert!(
			!has_authorization(&[], best_block_number),
			"an unreadable reply must lead to an authorize transaction, not to a skip"
		);
	}
}
