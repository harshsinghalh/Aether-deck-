/// Internal XInput coordinate convention. Hardware and HUD controls can share a report.
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub struct Gamepad {
    pub buttons: u16,
    pub left: [i16; 2],
    pub right: [i16; 2],
    pub triggers: [u8; 2],
}

/// Phone angular velocity in radians per second after device orientation correction.
#[derive(Debug, Clone, Copy, Default)]
pub struct Gyro {
    pub yaw: f32,
    pub pitch: f32,
}

impl Gamepad {
    /// Add rate-based aim to the physical stick with a radial noise floor.
    /// A gain of one requests full-scale deflection at one radian per second.
    pub fn with_gyro(mut self, gyro: Gyro, gain: f32, deadzone: f32) -> Self {
        if !gyro.yaw.is_finite()
            || !gyro.pitch.is_finite()
            || !gain.is_finite()
            || !deadzone.is_finite()
            || gain <= 0.0
            || deadzone < 0.0
        {
            return self;
        }
        let speed = gyro.yaw.hypot(gyro.pitch);
        if speed <= deadzone || !speed.is_finite() {
            return self;
        }
        let scale = ((speed - deadzone) * gain).min(1.0) * 32767.0;
        for (axis, rate) in self.right.iter_mut().zip([gyro.yaw, gyro.pitch]) {
            *axis = axis.saturating_add(((rate / speed) * scale).round() as i16);
        }
        self
    }

    #[cfg(any(windows, test))]
    pub(crate) fn ds4_buttons(self) -> (u16, u8) {
        // DS4 encodes the hat as one compass direction. Opposite inputs neutralize.
        let b = self.buttons;
        let hat = match b & 15 {
            1 => 0,
            9 => 1,
            8 => 2,
            10 => 3,
            2 => 4,
            6 => 5,
            4 => 6,
            5 => 7,
            _ => 8,
        };
        let mut bits = hat;
        for (mask, out) in [
            (0x4000, 4),
            (0x1000, 5),
            (0x2000, 6),
            (0x8000, 7),
            (0x100, 8),
            (0x200, 9),
            (0x20, 12),
            (0x10, 13),
            (0x40, 14),
            (0x80, 15),
        ] {
            if b & mask != 0 {
                bits |= 1 << out;
            }
        }
        if self.triggers[0] > 0 {
            bits |= 1 << 10
        }
        if self.triggers[1] > 0 {
            bits |= 1 << 11
        }
        (bits, u8::from(b & 0x400 != 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gyro_rejects_noise_and_saturates() {
        let pad = Gamepad {
            right: [30000, -30000],
            ..Default::default()
        };
        for yaw in [f32::NAN, f32::INFINITY, 0.03] {
            assert_eq!(pad.with_gyro(Gyro { yaw, pitch: 0.0 }, 2.0, 0.05), pad);
        }
        assert_eq!(
            pad.with_gyro(
                Gyro {
                    yaw: 1.,
                    pitch: -1.
                },
                2.,
                0.05
            )
            .right,
            [32767, -32768]
        );
    }
    #[test]
    fn ps_hat_face_and_system_buttons() {
        assert_eq!(Gamepad::default().ds4_buttons(), (8, 0));
        let pad = Gamepad {
            buttons: 0x1409,
            triggers: [0, 90],
            ..Default::default()
        };
        assert_eq!(pad.ds4_buttons(), (0x0821, 1));
    }
}
