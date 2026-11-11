//! How DirectWrite turns coverage into weight on this system: gamma and enhanced contrast.

use windows::Win32::Graphics::DirectWrite::{IDWriteFactory2, IDWriteRenderingParams1};
use windows::core::Interface;

use crate::raster::TextContrast;

/// The system's text rendering parameters (display gamma and grayscale enhanced contrast, as
/// set with the ClearType tuner), as Windows Terminal reads them.
pub(super) fn system_contrast(factory: &IDWriteFactory2) -> TextContrast {
    let Ok(params) = (unsafe { factory.CreateRenderingParams() }) else {
        return TextContrast::default();
    };
    let gamma = unsafe { params.GetGamma() };
    let enhanced_contrast = params
        .cast::<IDWriteRenderingParams1>()
        .map_or(1.0, |p| unsafe { p.GetGrayscaleEnhancedContrast() });
    TextContrast {
        gamma_ratios: gamma_ratios(gamma),
        enhanced_contrast,
    }
}

/// DirectWrite's alpha correction constants for a display gamma, from Windows Terminal's
/// `DWrite_GetGammaRatios` (dwrite_helpers.cpp, MIT, Copyright (c) Microsoft Corporation).
fn gamma_ratios(gamma: f32) -> [f32; 4] {
    const RATIOS: [[f32; 4]; 13] = [
        [0.0000, 0.0000, 0.0000, 0.0000],
        [0.0166, -0.0807, 0.2227, -0.0751],
        [0.0350, -0.1760, 0.4325, -0.1370],
        [0.0543, -0.2821, 0.6302, -0.1876],
        [0.0739, -0.3963, 0.8167, -0.2287],
        [0.0933, -0.5161, 0.9926, -0.2616],
        [0.1121, -0.6395, 1.1588, -0.2877],
        [0.1300, -0.7649, 1.3159, -0.3080],
        [0.1469, -0.8911, 1.4644, -0.3234],
        [0.1627, -1.0170, 1.6051, -0.3347],
        [0.1773, -1.1420, 1.7385, -0.3426],
        [0.1908, -1.2652, 1.8650, -0.3476],
        [0.2031, -1.3864, 1.9851, -0.3501],
    ];
    // Gamma 1.0 to 2.2 in steps of 0.1.
    let row = RATIOS[((gamma * 10.0).round() as i32).clamp(10, 22) as usize - 10];
    let (norm13, norm24) = (65536.0 / (255.0 * 255.0), 256.0 / 255.0);
    [
        norm13 * row[0],
        norm24 * row[1],
        norm13 * row[2],
        norm24 * row[3],
    ]
}

#[cfg(test)]
mod tests {
    #[test]
    fn gamma_ratios_match_windows_terminal() {
        // Its documented defaults for gamma 1.8.
        let expected = [0.148_054_42_f32, -0.894_594_6, 1.475_908, -0.324_668_26];
        let ratios = super::gamma_ratios(1.8);
        assert!(
            ratios
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 1e-5),
            "{ratios:?}"
        );
        assert_eq!(super::gamma_ratios(1.0), [0.0; 4]);
    }
}
