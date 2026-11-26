//! A sound's waveform, for any workspace that draws one: the loudest sample
//! of each span of a sound, and those peaks drawn as gray bars about the
//! middle, against the sound's own loudest, on clear. The image is plain
//! RGBA bytes, rows top to bottom, for the workspace to place as it draws.

use crate::Sound;

/// A waveform's bars.
pub const INK: [u8; 4] = [120, 120, 128, 255];

/// The loudest sample of each of `count` equal spans of a sound, from 0
/// to 1.
pub fn peaks(sound: &Sound, count: usize) -> Vec<f32> {
    peaks_of_samples(&sound.samples, count)
}

/// The loudest sample of each of `count` equal spans of interleaved stereo
/// samples, as a `Sound` or a mixed stretch of a film holds them, from 0
/// to 1.
pub fn peaks_of_samples(samples: &[f32], count: usize) -> Vec<f32> {
    let frames = samples.len() / Sound::CHANNELS;
    if frames == 0 || count == 0 {
        return Vec::new();
    }
    (0..count)
        .map(|span| {
            let (from, to) = (span * frames / count, ((span + 1) * frames / count).max(span * frames / count + 1).min(frames));
            samples[from * Sound::CHANNELS..to * Sound::CHANNELS].iter().fold(0.0f32, |most, sample| most.max(sample.abs()))
        })
        .collect()
}

/// A waveform `width` × `height`, as RGBA bytes, drawn from `peaks`: each
/// column a gray bar about the middle, as tall as the loudest peak under it
/// against the sound's loudest, on clear. Drawn against the sound's own
/// loudest peak, so a quiet track, a room tone with a door in it, still
/// shows where its sounds are.
pub fn draw(peaks: &[f32], width: u32, height: u32) -> Vec<u8> {
    let (width, height) = (width.max(1), height.max(2));
    let mut image = vec![0u8; (width * height * 4) as usize];
    if peaks.is_empty() {
        return image;
    }
    let loudest_of_all = peaks.iter().fold(0.0f32, |most, peak| most.max(*peak));
    let scale = if loudest_of_all > 0.0 { 1.0 / loudest_of_all } else { 1.0 };
    let middle = height as f32 / 2.0;
    for x in 0..width {
        let (from, to) = (x as usize * peaks.len() / width as usize, ((x as usize + 1) * peaks.len() / width as usize).min(peaks.len()));
        let loudest = peaks[from.min(peaks.len() - 1)..to.max(from + 1).min(peaks.len())].iter().fold(0.0f32, |most, peak| most.max(*peak));
        let reach = ((loudest * scale).clamp(0.0, 1.0) * middle).max(0.5);
        let (top, bottom) = ((middle - reach).floor().max(0.0) as u32, ((middle + reach).ceil() as u32).min(height));
        for y in top..bottom {
            let at = ((y * width + x) * 4) as usize;
            image[at..at + 4].copy_from_slice(&INK);
        }
    }
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Catches a waveform that does not follow its sound: a sound loud in
    /// its first half and silent in its second draws tall bars at the left
    /// and a thin line at the right, across the size asked for; and a quiet
    /// sound is drawn against its own loudest, as tall.
    #[test]
    fn a_waveform_follows_its_sound() {
        let mut samples = vec![0.9f32; 2 * 100];
        samples.extend(vec![0.0f32; 2 * 100]);
        let sound = Sound { rate: 48_000, samples };
        let peaks = peaks(&sound, 8);
        assert_eq!(peaks.len(), 8);
        assert!(peaks[0] > 0.8 && peaks[7] == 0.0);
        let (width, height) = (40, 24);
        let image = draw(&peaks, width, height);
        assert_eq!(image.len(), (width * height * 4) as usize);
        let pixel = |image: &[u8], x: u32, y: u32| -> [u8; 4] {
            let at = ((y * width + x) * 4) as usize;
            image[at..at + 4].try_into().unwrap()
        };
        assert_eq!(pixel(&image, 5, 2), INK, "the loud half is not tall");
        assert_eq!(pixel(&image, 35, 2), [0, 0, 0, 0], "the silent half is not flat");
        assert_eq!(pixel(&image, 35, height / 2), INK, "the silent half has no line");
        let quiet: Vec<f32> = peaks.iter().map(|peak| peak / 20.0).collect();
        assert_eq!(pixel(&draw(&quiet, width, height), 5, 2), INK, "a quiet sound is drawn flat");
        assert!(draw(&[], width, height).iter().all(|byte| *byte == 0), "no sound drew something");
        // A mixed stretch's raw samples give the same peaks as its sound.
        assert_eq!(peaks_of_samples(&sound.samples, 8), peaks);
        assert!(peaks_of_samples(&[], 8).is_empty());
    }
}
