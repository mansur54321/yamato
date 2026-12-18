//! Time is integrated, never multiplied by the instantaneous volume. A louder
//! kick accelerates a highlight without teleporting it along the ring.

use super::BANDS;

#[derive(Default, Clone, Copy)]
pub(super) struct Music {
    pub bass: f32,
    pub mid: f32,
    pub high: f32,
    pub beat: f32,
    pub tail: f32,
    pub turns: f32,
    pub drift: f32,
    pub pulse: Pulse,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Pulse {
    pub age: f32,
    pub power: f32,
}

impl Pulse {
    const DURATION: f32 = 1.9;

    fn step(&mut self, onset: f32, bass: f32, dt: f32) {
        // A front has to reach the tips before the next one can launch.
        // A sustained loud note has no new attack and cannot retrigger it.
        if self.power > 0. {
            self.age += dt;
            if self.age >= Self::DURATION {
                self.power = 0.;
            }
        }
        if self.power == 0. && onset > 0.49 && bass > 0.52 {
            self.age = 0.;
            self.power = bass;
        }
        if self.power > 0. && self.age < 0.055 {
            self.power = self.power.max(0.6 * bass + 0.4 * onset);
        }
    }

    pub fn intensity(self) -> f32 {
        let envelope = (self.age / 0.07).min(1.) * ((Self::DURATION - self.age) / 0.22).clamp(0., 1.);
        envelope * self.power
    }
}

fn band(bins: &[f64]) -> f32 {
    // CAVA is logarithmic. Keep a pure note audible, but give a chord more
    // weight than a single noisy bin. Ease into the top of the range.
    let mut power = 0.;
    let mut peak = 0.0_f64;
    for &v in bins {
        peak = peak.max(v);
        power += v * v;
    }
    let rms = (power / bins.len() as f64).sqrt();
    let x = ((0.67 * peak + 0.8 * rms - 2.) / 177.).clamp(0., 1.) as f32;
    x * (1.55 - 0.55 * x)
}

impl Music {
    pub fn energy(self) -> f32 {
        self.bass.max(self.mid).max(self.high).max(self.beat).max(self.tail)
    }

    pub fn advance(&mut self, bins: &[f64; BANDS], dt: f32) -> bool {
        self.bass = band(&bins[..58]);
        self.mid = band(&bins[58..155]);
        self.high = band(&bins[155..]);
        // A transient and its afterglow travel at different speeds. Neither
        // path uses a BPM guess or a free-running beat.
        let onset = ((self.bass - self.tail) * 2.1).clamp(0., 1.);
        self.pulse.step(onset, self.bass, dt);
        self.beat = onset.max(self.beat * (-dt / 0.125).exp());
        self.tail += (self.bass - self.tail) * (1. - (-dt / 0.215).exp());
        if self.energy() < 0.004 {
            // Let a short drum hit travel all the way to the tips. During
            // rests the light coasts without spinning up the dial.
            *self = Self { turns: self.turns, drift: self.drift, pulse: self.pulse, ..Self::default() };
            return self.pulse.power > 0.;
        }
        self.turns = (self.turns
            + dt * (0.13 * self.energy() + 0.44 * self.mid + 0.31 * self.high + 0.86 * self.beat + 0.19 * self.bass))
            .rem_euclid(12.);
        self.drift += dt * (0.23 * self.mid + 0.45 * self.bass + 1.5 * self.beat);
        true
    }

    pub fn quiet(&mut self) {
        *self = Self { turns: self.turns, drift: self.drift, ..Self::default() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_registers_reach_different_lights() {
        for (index, expected) in [(0, [true, false, false]), (121, [false, true, false]), (255, [false, false, true])] {
            let mut signal = [0.; BANDS];
            signal[index] = 154.;
            let mut m = Music::default();
            assert!(m.advance(&signal, 0.01));
            assert_eq!([m.bass, m.mid, m.high].map(|v| v > 0.4), expected);
            assert_eq!(m.beat > 0., expected[0]);
        }
    }

    #[test]
    fn each_attack_produces_only_one_sweep() {
        for hz in [50, 60, 144, 200] {
            let dt = 1. / hz as f32;
            let mut music = Music::default();
            let mut signal = [0.; BANDS];
            signal[0..30].fill(215.);
            let mut shots = Vec::new();
            for i in 0..hz * 9 {
                let tone = if (i / hz) % 2 == 0 { &signal } else { &[0.; BANDS] };
                music.advance(tone, dt);
                if music.pulse.power > 0. && music.pulse.age == 0. {
                    shots.push(i / hz);
                }
                assert!((0.0..=1.).contains(&music.pulse.intensity()));
            }
            assert_eq!(shots, [0, 2, 4, 6, 8]);
            for _ in 0..2 * hz {
                music.advance(&signal, dt);
            }
            assert_eq!(music.pulse.intensity(), 0.);
            music.quiet();
            assert_eq!(music.pulse.power, 0.);
            assert_eq!(music.energy(), 0.);
        }
    }

    #[test]
    fn a_short_hit_reaches_the_tips_even_if_silence_follows() {
        let mut music = Music::default();
        let signal = [234.; BANDS];
        music.advance(&signal, 0.005);
        for _ in 0..200 {
            music.advance(&[0.; BANDS], 0.005);
        }
        assert_eq!(music.energy(), 0.);
        assert!(music.pulse.intensity() > 0.5);
        for _ in 0..260 {
            music.advance(&[0.; BANDS], 0.005);
        }
        assert_eq!(music.pulse.intensity(), 0.);
        assert_eq!(music.pulse.power, 0.);
    }

    #[test]
    fn steady_note_moves_smoothly_then_rests_without_phase_reset() {
        let mut phases = Vec::new();
        for hz in [60, 144, 200] {
            let mut m = Music::default();
            let signal = [83.; BANDS];
            for _ in 0..hz {
                let old = m.turns;
                assert!(m.advance(&signal, 1. / hz as f32));
                assert!(m.turns > old && m.turns - old < 0.04);
            }
            assert!(m.beat < 0.05);
            phases.push(m.turns);
            for _ in 0..2 * hz {
                m.advance(&[0.; BANDS], 1. / hz as f32);
            }
            let stopped = m.turns;
            assert!(!m.advance(&[0.; BANDS], 0.01));
            assert_eq!(m.energy(), 0.);
            assert_eq!(m.turns, stopped);
        }
        assert!((phases[0] - phases[2]).abs() < 0.025);
    }
}
