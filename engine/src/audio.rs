//! Audio playback through cpal with a linear resampler and a soft ring
//! buffer. The callback is the master clock: frames it consumes advance the
//! shared clock, and video presentation follows.

use crate::core::ArcClock;
use crate::{AudioFrame, BoundedQueue};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct AudioShared {
    ring: Mutex<VecDeque<f32>>,
    paused: AtomicBool,
    /// f32 gain, bit-packed.
    gain_bits: AtomicU32,
    device_rate: u32,
    device_channels: usize,
    frames_played: AtomicU64,
}

const RING_CAPACITY: usize = 1 << 15;
const RING_LOW_WATER: usize = RING_CAPACITY - 8192;
const PTS_JUMP_SECONDS: f64 = 0.5;

pub struct AudioOutput {
    #[allow(dead_code)]
    stream: cpal::Stream,
    clock: ArcClock,
    shared: Arc<AudioShared>,
}

impl AudioOutput {
    pub fn open(
        queue: Arc<BoundedQueue<AudioFrame>>,
        clock: ArcClock,
        gain: f32,
    ) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no audio output device")?;
        let config = device
            .default_output_config()
            .map_err(|e| format!("no default audio config: {e}"))?;
        let device_rate = config.sample_rate().0;
        let device_channels = config.channels().max(1) as usize;

        let shared = Arc::new(AudioShared {
            ring: Mutex::new(VecDeque::with_capacity(1 << 16)),
            paused: AtomicBool::new(false),
            gain_bits: AtomicU32::new(gain.to_bits()),
            device_rate,
            device_channels,
            frames_played: AtomicU64::new(0),
        });

        // Feeder thread: decode-queue -> resampler -> ring. It never drops a
        // decoded frame; when the ring is nearly full it pauses so the bounded
        // audio queue applies backpressure to the decoder.
        let feeder_shared = shared.clone();
        let feeder_clock = clock.clone();
        let feeder_queue = queue.clone();
        std::thread::spawn(move || {
            let mut resampler = LinearResampler::default();
            let mut carry_pts: Option<f64> = None;
            let mut epoch_seen = feeder_clock.epoch.load(Ordering::SeqCst);
            // The clock starts inactive, so the very first audio frame must
            // establish the baseline even though the epoch has not changed.
            let mut needs_rebase = true;
            let mut pending_output: Vec<f32> = Vec::new();
            loop {
                // Load/seek bumps the epoch. Pick it up even while paused so
                // stale ring data and pending audio are discarded immediately.
                let epoch = feeder_clock.epoch.load(Ordering::SeqCst);
                if epoch != epoch_seen {
                    epoch_seen = epoch;
                    feeder_shared.ring.lock().unwrap().clear();
                    pending_output.clear();
                    resampler = LinearResampler::default();
                    carry_pts = None;
                    needs_rebase = true;
                    *feeder_clock.base.lock().unwrap() = 0.0;
                    *feeder_clock.played.lock().unwrap() = 0;
                    feeder_shared.frames_played.store(0, Ordering::SeqCst);
                    *feeder_clock.active.lock().unwrap() = false;
                }

                if feeder_shared.paused.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }

                if !pending_output.is_empty() {
                    let mut ring = feeder_shared.ring.lock().unwrap();
                    let room = RING_CAPACITY.saturating_sub(ring.len());
                    if room == 0 {
                        drop(ring);
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    let take = room.min(pending_output.len());
                    ring.extend(pending_output.drain(..take));
                    if !pending_output.is_empty() {
                        drop(ring);
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                }

                {
                    let ring = feeder_shared.ring.lock().unwrap();
                    if ring.len() > RING_LOW_WATER {
                        drop(ring);
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                }

                let frame = match feeder_queue.pop() {
                    Some(frame) => frame,
                    None => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                };

                if needs_rebase {
                    needs_rebase = false;
                    feeder_shared.ring.lock().unwrap().clear();
                    *feeder_clock.base.lock().unwrap() = frame.pts.max(0.0);
                    *feeder_clock.rate.lock().unwrap() = feeder_shared.device_rate;
                    feeder_shared.frames_played.store(0, Ordering::SeqCst);
                    *feeder_clock.played.lock().unwrap() = 0;
                    *feeder_clock.active.lock().unwrap() = true;
                    carry_pts = Some(frame.pts);
                    resampler = LinearResampler::default();
                } else if carry_pts.is_some_and(|prev| (frame.pts - prev).abs() > PTS_JUMP_SECONDS)
                {
                    // A large PTS jump inside one epoch (e.g. live splice or
                    // format rotation) re-bases the master clock.
                    feeder_shared.ring.lock().unwrap().clear();
                    pending_output.clear();
                    *feeder_clock.base.lock().unwrap() = frame.pts.max(0.0);
                    feeder_shared.frames_played.store(0, Ordering::SeqCst);
                    *feeder_clock.played.lock().unwrap() = 0;
                    carry_pts = Some(frame.pts);
                } else {
                    carry_pts = Some(frame.pts);
                }

                // Mixdown to stereo, resample to the device rate.
                let stereo = mixdown_stereo(&frame.samples);
                pending_output =
                    resampler.process(&stereo, frame.sample_rate, feeder_shared.device_rate);
            }
        });

        let stream = device
            .build_output_stream(
                &config.into(),
                {
                    let shared = shared.clone();
                    let clock = clock.clone();
                    move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        let channels = shared.device_channels.max(1);
                        let n = data.len() / channels;
                        let mut ring = shared.ring.lock().unwrap();
                        let gain = f32::from_bits(shared.gain_bits.load(Ordering::Relaxed));
                        let paused = shared.paused.load(Ordering::Relaxed);
                        let mut consumed = 0usize;
                        for frame_idx in 0..n {
                            for ch in 0..channels {
                                let sample = if paused {
                                    0.0
                                } else {
                                    ring.pop_front().unwrap_or(0.0) * gain
                                };
                                data[frame_idx * channels + ch] = sample;
                            }
                            if !paused {
                                consumed += 1;
                            }
                        }
                        if consumed > 0 {
                            shared
                                .frames_played
                                .fetch_add(consumed as u64, Ordering::SeqCst);
                            *clock.played.lock().unwrap() =
                                shared.frames_played.load(Ordering::SeqCst);
                        }
                    }
                },
                |err| tracing::warn!("audio stream error: {err}"),
                None,
            )
            .map_err(|e| format!("could not open audio stream: {e}"))?;
        stream
            .play()
            .map_err(|e| format!("could not start audio stream: {e}"))?;

        *clock.rate.lock().unwrap() = device_rate;

        Ok(Self {
            stream,
            clock,
            shared,
        })
    }

    /// Clears buffered audio and deactivates the master clock until the next
    /// epoch delivers its first audio frame.
    pub fn reset(&self) {
        self.shared.ring.lock().unwrap().clear();
        self.shared.frames_played.store(0, Ordering::SeqCst);
        *self.clock.base.lock().unwrap() = 0.0;
        *self.clock.played.lock().unwrap() = 0;
        *self.clock.active.lock().unwrap() = false;
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    pub fn set_gain(&self, gain: f32) {
        self.shared
            .gain_bits
            .store(gain.to_bits(), Ordering::Relaxed);
    }
}

fn mixdown_stereo(samples: &[f32]) -> Vec<f32> {
    // Interleaved input; fold odd channel counts in pairs.
    let mut out = Vec::with_capacity(samples.len());
    let (pairs, remainder) = samples.as_chunks::<2>();
    for c in pairs {
        out.push(c[0]);
        out.push(c[1]);
    }
    for s in remainder {
        out.push(*s);
    }
    out
}

/// Linear-interpolation resampler carrying a fractional position across calls.
#[derive(Default)]
struct LinearResampler {
    prev_l: f32,
    prev_r: f32,
    have_prev: bool,
    frac: f64,
}

impl LinearResampler {
    fn process(&mut self, input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
        if src_rate == dst_rate {
            self.have_prev = false;
            return input.to_vec();
        }
        let ratio = src_rate as f64 / dst_rate as f64;
        let frames = input.len() / 2;
        let mut out = Vec::with_capacity(((frames as f64) / ratio).ceil() as usize + 2);

        let mut prev_l = self.prev_l;
        let mut prev_r = self.prev_r;
        let mut have_prev = self.have_prev;
        let mut pos = self.frac;

        let mut index = 0usize;
        loop {
            if pos >= 1.0 {
                if index + 1 < frames {
                    prev_l = input[index * 2];
                    prev_r = input[index * 2 + 1];
                    have_prev = true;
                    index += 1;
                    pos -= 1.0;
                    continue;
                }
                break;
            }
            if !have_prev || index >= frames {
                break;
            }
            let cur_l = input[index * 2];
            let cur_r = input[index * 2 + 1];
            let t = pos as f32;
            out.push(prev_l + (cur_l - prev_l) * t);
            out.push(prev_r + (cur_r - prev_r) * t);
            pos += ratio;
        }

        if index < frames {
            self.prev_l = input[index * 2];
            self.prev_r = input[index * 2 + 1];
            self.have_prev = true;
        }
        self.frac = pos;
        out
    }
}
