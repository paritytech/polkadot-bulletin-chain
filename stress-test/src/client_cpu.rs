// Copyright (C) Parity Technologies (UK) Ltd.
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

pub const SATURATION_THRESHOLD: f64 = 0.8;

fn timeval_duration(time: libc::timeval) -> Duration {
	Duration::new(time.tv_sec as u64, time.tv_usec as u32 * 1000)
}

fn process_cpu_time() -> Duration {
	let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
	let status = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
	assert_eq!(status, 0, "getrusage(RUSAGE_SELF) failure");
	timeval_duration(usage.ru_utime) + timeval_duration(usage.ru_stime)
}

fn core_count() -> usize {
	std::thread::available_parallelism().map_or(1, usize::from)
}

pub fn utilization(cpu_time: Duration, wall_time: Duration, core_count: usize) -> f64 {
	let capacity = wall_time.as_secs_f64() * core_count as f64;
	if capacity > 0.0 {
		cpu_time.as_secs_f64() / capacity
	} else {
		0.0
	}
}

pub struct ClientCpuMeter {
	start_cpu_time: Duration,
}

impl ClientCpuMeter {
	pub fn new() -> Self {
		Self { start_cpu_time: process_cpu_time() }
	}

	pub fn cpu_time(&self) -> Duration {
		process_cpu_time().saturating_sub(self.start_cpu_time)
	}
}

pub fn phase_utilization(phase: &str, cpu_time: Duration, wall_time: Duration) -> f64 {
	let core_count = core_count();
	let utilization = utilization(cpu_time, wall_time, core_count);
	if utilization >= SATURATION_THRESHOLD {
		tracing::warn!(
			"{phase} phase: the stress tool used {:.0}% of its {core_count} CPU core(s); the \
			 result is a limit of the stress tool, not of the node. Use more cores or more \
			 stress tool instances",
			utilization * 100.0
		);
	}
	utilization
}

impl Default for ClientCpuMeter {
	fn default() -> Self {
		Self::new()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Instant;

	#[test]
	fn core_fraction() {
		assert_eq!(
			utilization(Duration::from_secs(6), Duration::from_secs(2), 4),
			0.75,
			"6 CPU seconds in 2 seconds on 4 cores is 3 of 4 cores; a wrong fraction hides or \
			 invents a client bottleneck"
		);
		assert_eq!(
			utilization(Duration::from_secs(1), Duration::ZERO, 4),
			0.0,
			"an empty phase must not divide by zero"
		);
	}

	#[test]
	fn busy_loop_cpu_time() {
		let meter = ClientCpuMeter::new();
		let start = Instant::now();
		let mut sum = 0u64;
		while start.elapsed() < Duration::from_millis(200) {
			sum = sum.wrapping_add(std::hint::black_box(1));
		}
		let cpu_time = meter.cpu_time();
		assert!(
			cpu_time >= Duration::from_millis(100),
			"a thread that computes for 200 ms must show in the process CPU time, or the \
			 saturation warning never appears; measured {cpu_time:?} (sum {sum})"
		);
	}
}
