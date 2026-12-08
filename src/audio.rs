use std::{collections::VecDeque, f64::consts::PI};

pub const ASR_RATE: u64 = 16_000;
const PHASES: usize = 256;

#[derive(Clone, Copy, Debug)]
pub enum Encoding {
    Pcm,
    Float,
}

#[derive(Clone, Copy, Debug)]
pub struct AudioFormat {
    pub rate: u32,
    pub channels: usize,
    pub bits: u16,
    pub encoding: Encoding,
}

impl AudioFormat {
    pub fn frame_bytes(self) -> usize {
        self.channels * usize::from(self.bits / 8)
    }

    pub fn mono(self, frame: &[u8]) -> f32 {
        let mut sum = 0.0;
        for bytes in frame.chunks_exact(usize::from(self.bits / 8)) {
            let sample = match (self.encoding, bytes) {
                (Encoding::Pcm, &[value]) => (f32::from(value) - 128.0) / 128.0,
                (Encoding::Pcm, &[a, b]) => f32::from(i16::from_le_bytes([a, b])) / 32768.0,
                (Encoding::Pcm, &[a, b, c]) => {
                    // Shift the signed 24-bit value into the high bits of i32.
                    i32::from_le_bytes([0, a, b, c]) as f32 / 2_147_483_648.0
                }
                (Encoding::Pcm, &[a, b, c, d]) => {
                    i32::from_le_bytes([a, b, c, d]) as f32 / 2_147_483_648.0
                }
                (Encoding::Float, &[a, b, c, d]) => f32::from_le_bytes([a, b, c, d]),
                (Encoding::Float, &[a, b, c, d, e, f, g, h]) => {
                    f64::from_le_bytes([a, b, c, d, e, f, g, h]) as f32
                }
                _ => unreachable!("validated WASAPI format"),
            };
            if sample.is_finite() {
                sum += sample.clamp(-1.0, 1.0);
            }
        }
        sum / self.channels as f32
    }
}

pub struct AudioBlock {
    pub frames: usize,
    pub discontinuity: bool,
    // WASAPI marks silent packets without guaranteeing a readable payload.
    pub data: Option<Vec<u8>>,
}

/// Streaming windowed-sinc resampler. Integer positions keep the output clock
/// independent of both callback boundaries and recording length.
pub struct Resampler {
    input_rate: u64,
    received: u64,
    position: u64,
    radius: i64,
    kernels: Vec<Vec<f32>>,
    history_start: i64,
    history: VecDeque<f32>,
}

impl Resampler {
    pub fn new(input_rate: u32) -> Self {
        let input_rate = u64::from(input_rate);
        assert!(input_rate > 0);
        let (radius, kernels) = if input_rate == ASR_RATE {
            (0, Vec::new())
        } else {
            let radius = (32 * input_rate).div_ceil(48_000).max(32) as i64;
            let cutoff = 0.45 * ASR_RATE.min(input_rate) as f64 / input_rate as f64;
            let kernels = (0..PHASES)
                .map(|phase| {
                    let fraction = phase as f64 / PHASES as f64;
                    let mut weights: Vec<f64> = (-radius..=radius)
                        .map(|offset| {
                            let distance = offset as f64 - fraction;
                            let angle = 2.0 * PI * cutoff * distance;
                            let sinc = if angle == 0.0 {
                                1.0
                            } else {
                                angle.sin() / angle
                            };
                            let window = 0.5 + 0.5 * (PI * distance / (radius + 1) as f64).cos();
                            sinc * window
                        })
                        .collect();
                    let gain: f64 = weights.iter().sum();
                    weights
                        .drain(..)
                        .map(|weight| (weight / gain) as f32)
                        .collect()
                })
                .collect();
            (radius, kernels)
        };
        Self {
            input_rate,
            received: 0,
            position: 0,
            radius,
            kernels,
            history_start: -radius,
            history: std::iter::repeat_n(0.0, radius as usize).collect(),
        }
    }

    pub fn push(&mut self, mono: impl IntoIterator<Item = f32>, output: &mut Vec<f32>) {
        if self.input_rate == ASR_RATE {
            output.extend(mono);
            return;
        }
        self.history.extend(mono);
        self.received = (self.history_start + self.history.len() as i64) as u64;
        self.emit(false, output);
    }

    pub fn finish(&mut self, output: &mut Vec<f32>) {
        if self.input_rate != ASR_RATE {
            self.history
                .extend(std::iter::repeat_n(0.0, self.radius as usize));
            self.emit(true, output);
        }
    }

    fn emit(&mut self, finishing: bool, output: &mut Vec<f32>) {
        let end = self.received * ASR_RATE;
        while self.position + self.input_rate <= end {
            let center = (self.position / ASR_RATE) as i64;
            if !finishing && center + self.radius >= self.received as i64 {
                break;
            }
            let phase = (self.position % ASR_RATE) as usize * PHASES / ASR_RATE as usize;
            let offset = (center - self.radius - self.history_start) as usize;
            let sample: f32 = self.kernels[phase]
                .iter()
                .enumerate()
                .map(|(i, weight)| self.history[offset + i] * weight)
                .sum();
            output.push(sample);
            self.position += self.input_rate;
        }
        let next_start = (self.position / ASR_RATE) as i64 - self.radius;
        let consumed = ((next_start - self.history_start) as usize).min(self.history.len());
        self.history.drain(..consumed);
        self.history_start += consumed as i64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(input: &[f32], rate: u32, block_size: usize) -> Vec<f32> {
        let mut resampler = Resampler::new(rate);
        let mut output = Vec::new();
        for block in input.chunks(block_size) {
            resampler.push(block.iter().copied(), &mut output);
        }
        let before_finish = output.len();
        resampler.finish(&mut output);
        assert!(
            output.len() > before_finish,
            "stop must flush the filter tail"
        );
        output
    }

    #[test]
    fn continuous_clock_and_filter_at_both_device_rates() {
        for rate in [44_100, 48_000] {
            let length = rate as usize + 13;
            let tone = |frequency: f64| {
                (0..length)
                    .map(move |i| (2.0 * PI * frequency * i as f64 / f64::from(rate)).sin() as f32)
            };
            let input: Vec<_> = tone(1000.0).collect();
            let whole = convert(&input, rate, length);
            let blocked = convert(&input, rate, 137);
            assert_eq!(
                whole, blocked,
                "{rate} Hz must not change across packet boundaries"
            );
            assert_eq!(
                blocked.len() as u64,
                length as u64 * ASR_RATE / u64::from(rate)
            );
            for (i, &sample) in blocked.iter().enumerate().take(15_000).skip(100) {
                let expected = (2.0 * PI * 1000.0 * i as f64 / ASR_RATE as f64).sin() as f32;
                assert!((sample - expected).abs() < 0.002);
            }
            let ultrasonic: Vec<_> = tone(12_000.0).collect();
            let filtered = convert(&ultrasonic, rate, 251);
            assert!(
                filtered[100..15_000]
                    .iter()
                    .all(|sample| sample.abs() < 0.005)
            );
        }
    }
}
// Shared conversion for the console stand and the tray application.
