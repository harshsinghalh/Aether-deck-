//! Four timestamp clock samples in microseconds. A sample's offset is remote minus local.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockSample {
    pub rtt_us: u64,
    pub offset_us: i64,
}
impl ClockSample {
    pub fn new(send: u64, arrival: u64, reply: u64, received: u64) -> Option<Self> {
        let rtt_us = received
            .checked_sub(send)?
            .checked_sub(reply.checked_sub(arrival)?)?;
        let offset =
            (i128::from(arrival) - i128::from(send) + i128::from(reply) - i128::from(received)) / 2;
        Some(Self {
            rtt_us,
            offset_us: i64::try_from(offset).ok()?,
        })
    }
}
/// Allocation-free window. Select the path with the least observed queueing delay.
#[derive(Debug, Default)]
pub struct Clock {
    samples: [Option<ClockSample>; 16],
    slot: usize,
}
impl Clock {
    pub fn push(&mut self, sample: ClockSample) {
        self.samples[self.slot] = Some(sample);
        self.slot = (self.slot + 1) % self.samples.len();
    }
    pub fn best(&self) -> Option<ClockSample> {
        self.samples
            .iter()
            .flatten()
            .min_by_key(|s| s.rtt_us)
            .copied()
    }
    pub fn local_pts(&self, remote_us: u64) -> Option<u64> {
        u64::try_from(i128::from(remote_us) - i128::from(self.best()?.offset_us)).ok()
    }
}
