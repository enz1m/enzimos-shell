#[derive(Default)]
pub(crate) struct Spectrum {
    filters: [[f32; 2]; 2],
    weights: [f32; 3],
}

impl Spectrum {
    pub(crate) fn analyze(&mut self, pcm: &[u8]) -> (u8, [u8; 3]) {
        let mut energy = [0.0_f32; 3];
        let mut peak = 0;
        // Two low-pass filters split 8 kHz stereo near 200 Hz and 1.5 kHz.
        // Sum channel energies separately so out-of-phase audio doesn't cancel.
        for pair in pcm.as_chunks::<4>().0 {
            for (bytes, [low, wide]) in pair.as_chunks::<2>().0.iter().zip(&mut self.filters) {
                let sample = i16::from_ne_bytes(*bytes);
                peak = peak.max(sample.unsigned_abs());
                let x = f32::from(sample);
                *low += 0.145 * (x - *low);
                *wide += 0.69 * (x - *wide);
                for (sum, band) in energy.iter_mut().zip([*low, *wide - *low, x - *wide]) {
                    *sum += band * band;
                }
            }
        }
        if peak < 256 {
            self.weights = [0.0; 3];
            return (0, [0; 3]);
        }
        energy[2] *= 5.0;
        let total = energy.iter().sum::<f32>();
        let blend = if self.weights == [0.0; 3] { 1.0 } else { 0.12 };
        for (weight, value) in self.weights.iter_mut().zip(energy) {
            *weight += blend * (value / total - *weight);
        }
        let [bass, mid, treble] = self.weights;
        let rgb = [
            255.0 * bass + 120.0 * mid + 10.0 * treble,
            48.0 * bass + 45.0 * mid + 240.0 * treble,
            16.0 * bass + 255.0 * mid + 235.0 * treble,
        ];
        let color = rgb.map(|channel| ((channel / 8.0).round() * 8.0) as u8);
        let level = (50.0 * (f32::from(peak) / 32768.0).sqrt()).round() as u8 * 2;
        (level, color)
    }
}
