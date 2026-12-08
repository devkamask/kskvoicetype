use crate::audio::{ASR_RATE, Resampler};
use hound::{SampleFormat, WavReader};
use std::{error::Error, io::Read};

pub fn read_wav(
    mut wav: WavReader<impl Read>,
    stop_ms: Option<u64>,
) -> Result<(Vec<f32>, u64), Box<dyn Error>> {
    let spec = wav.spec();
    if spec.channels == 0 || !(1..=384_000).contains(&spec.sample_rate) {
        return Err("invalid or unsupported WAV channels or sample rate".into());
    }
    let rate = u64::from(spec.sample_rate);
    let total = u64::from(wav.duration());
    let limit = stop_ms
        .map_or(total, |ms| ms.saturating_mul(rate) / 1000)
        .min(total);
    let channels = usize::from(spec.channels);
    let mut samples: Box<dyn Iterator<Item = Result<f32, hound::Error>>> = match spec.sample_format
    {
        SampleFormat::Int if matches!(spec.bits_per_sample, 8 | 16 | 24 | 32) => {
            let scale = (1_u32 << (spec.bits_per_sample - 1)) as f32;
            Box::new(
                wav.samples::<i32>()
                    .map(move |sample| sample.map(|s| s as f32 / scale)),
            )
        }
        SampleFormat::Float if spec.bits_per_sample == 32 => Box::new(wav.samples::<f32>()),
        _ => return Err("expected PCM or 32-bit float WAV".into()),
    };
    let mut resampler = Resampler::new(spec.sample_rate);
    let mut audio = Vec::new();
    let mut mono = Vec::with_capacity(1024);
    for _ in 0..limit {
        let mut sum = 0.0;
        for _ in 0..channels {
            let sample = samples.next().ok_or("short WAV")??;
            if sample.is_finite() {
                sum += sample.clamp(-1.0, 1.0);
            }
        }
        mono.push(sum / channels as f32);
        if mono.len() == mono.capacity() {
            resampler.push(mono.drain(..), &mut audio);
        }
    }
    resampler.push(mono, &mut audio);
    resampler.finish(&mut audio);
    Ok((audio, total * ASR_RATE / rate))
}
