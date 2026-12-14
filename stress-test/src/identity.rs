// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: Apache-2.0

use anyhow::{ensure, Result};
use std::{collections::HashMap, sync::OnceLock};

const MAX_ID_LENGTH: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunIdentity {
	run_id: Option<String>,
	instance_id: Option<String>,
}

fn validate_id(option: &str, id: &str) -> Result<()> {
	ensure!(
		!id.is_empty() &&
			id.len() <= MAX_ID_LENGTH &&
			id.chars().all(|character| character.is_ascii_alphanumeric() ||
				character == '-' ||
				character == '_'),
		"invalid {option} '{id}': use 1 to {MAX_ID_LENGTH} characters from A-Z, a-z, 0-9, '-' \
		 and '_'"
	);
	Ok(())
}

impl RunIdentity {
	pub fn new(run_id: Option<String>, instance_id: Option<String>) -> Result<Self> {
		if let Some(run_id) = &run_id {
			validate_id("--run-id", run_id)?;
		}
		if let Some(instance_id) = &instance_id {
			validate_id("--instance-id", instance_id)?;
		}
		Ok(Self { run_id, instance_id })
	}

	pub fn run_id(&self) -> Option<&str> {
		self.run_id.as_deref()
	}

	pub fn instance_id(&self) -> Option<&str> {
		self.instance_id.as_deref()
	}

	pub fn metric_labels(&self) -> HashMap<String, String> {
		[("run_id", &self.run_id), ("instance_id", &self.instance_id)]
			.into_iter()
			.filter_map(|(label, id)| Some((label.to_string(), id.clone()?)))
			.collect()
	}

	pub fn account_seed(&self, base_seed: &str) -> String {
		match &self.instance_id {
			Some(instance_id) => format!("{base_seed}_{instance_id}"),
			None => base_seed.to_string(),
		}
	}

	pub fn one_shot_account_seed(&self, base_seed: &str, run_start_unix_millis: u128) -> String {
		self.account_seed(&format!("{base_seed}_{run_start_unix_millis}"))
	}

	pub fn hop_submitter_uri(&self, index: usize) -> String {
		match (&self.instance_id, index) {
			(Some(instance_id), index) => format!("//HopSubmitter/{instance_id}/{index}"),
			(None, 0) => "//HopSubmitter".to_string(),
			(None, index) => format!("//HopSubmitter/{index}"),
		}
	}
}

static RUN_IDENTITY: OnceLock<RunIdentity> = OnceLock::new();

pub fn init(identity: RunIdentity) -> Result<()> {
	RUN_IDENTITY
		.set(identity)
		.map_err(|_| anyhow::anyhow!("the run identity is already in use"))
}

pub fn run_identity() -> &'static RunIdentity {
	RUN_IDENTITY.get_or_init(RunIdentity::default)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn identity(run_id: Option<&str>, instance_id: Option<&str>) -> RunIdentity {
		RunIdentity::new(run_id.map(String::from), instance_id.map(String::from))
			.expect("invalid test identity")
	}

	#[test]
	fn instance_account_separation() {
		let host_a = identity(Some("run-1"), Some("host-a"));
		let host_b = identity(Some("run-1"), Some("host-b"));
		assert_ne!(
			host_a.account_seed("B2read_131072"),
			host_b.account_seed("B2read_131072"),
			"two instances of one run must not sign with the same accounts, or their nonces \
			 collide and one instance's transactions are invalid"
		);
		assert_ne!(
			host_a.hop_submitter_uri(0),
			host_b.hop_submitter_uri(0),
			"two instances must not share HOP submitter accounts, or they share rate limits \
			 and byte quotas"
		);
	}

	#[test]
	fn one_shot_account_separation() {
		let single_instance = identity(None, None);
		assert_ne!(
			single_instance.one_shot_account_seed("B2read_131072", 1_797_000_000_000),
			single_instance.one_shot_account_seed("B2read_131072", 1_797_000_060_000),
			"a one-shot account sends one transaction at nonce 0, so a later run on the same \
			 chain must not derive the accounts of an earlier run"
		);
		assert_ne!(
			identity(None, Some("host-a")).one_shot_account_seed("B2read_131072", 1),
			identity(None, Some("host-b")).one_shot_account_seed("B2read_131072", 1),
			"two instances that start in the same millisecond must not share one-shot accounts"
		);
	}

	#[test]
	fn accounts_without_instance_id() {
		let identity = identity(None, None);
		assert_eq!(
			(
				identity.account_seed("B2read_131072"),
				identity.hop_submitter_uri(0),
				identity.hop_submitter_uri(3)
			),
			(
				"B2read_131072".to_string(),
				"//HopSubmitter".to_string(),
				"//HopSubmitter/3".to_string()
			),
			"a run without --instance-id must use the same accounts as before the option \
			 existed, so their authorizations on long-lived chains stay valid"
		);
	}

	#[test]
	fn metric_label_set() {
		assert_eq!(
			identity(Some("run-1"), Some("host-a")).metric_labels(),
			HashMap::from([
				("run_id".to_string(), "run-1".to_string()),
				("instance_id".to_string(), "host-a".to_string())
			]),
			"both ids must be labels, so a query can sum instances by run"
		);
		assert!(
			identity(None, None).metric_labels().is_empty(),
			"a run without ids must not change the existing series"
		);
	}

	#[test]
	fn id_validation() {
		for id in ["", "has space", "slash/inside", &"x".repeat(MAX_ID_LENGTH + 1)] {
			assert!(
				RunIdentity::new(None, Some(id.to_string())).is_err(),
				"'{id}' must not become a part of an account derivation path or a label value"
			);
		}
	}
}
