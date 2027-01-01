//! The QR code a phone scans, as a bare module matrix.
//!
//! Only the matrix lives here. Drawing it is the UI's job, which keeps this
//! crate free of the desktop's image pipeline and lets the settings panel pick
//! its own scale and colours.

use qrcode::{Color, QrCode};

/// Dark modules of a QR code, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    width: usize,
    dark: Vec<bool>,
}

impl QrMatrix {
    pub fn width(&self) -> usize {
        self.width
    }

    pub fn dark(&self, x: usize, y: usize) -> bool {
        self.dark
            .get(y.saturating_mul(self.width).saturating_add(x))
            .copied()
            .unwrap_or(false)
    }
}

/// Encode `text`. Returns `None` when the payload does not fit a QR code, which
/// for a short pairing URL cannot happen in practice.
pub fn matrix(text: &str) -> Option<QrMatrix> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let dark = code
        .to_colors()
        .into_iter()
        .map(|color| color == Color::Dark)
        .collect();
    Some(QrMatrix { width, dark })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pairing_url_encodes_with_finder_patterns_in_the_corners() {
        let matrix = matrix("http://192.168.1.23:26743/#pair=K7M2Q9").unwrap();
        assert!(matrix.width() >= 21);
        // Every QR code starts with three 7x7 finder patterns.
        for (x, y) in [(0, 0), (matrix.width() - 7, 0), (0, matrix.width() - 7)] {
            assert!(matrix.dark(x, y), "finder corner {x},{y}");
            assert!(matrix.dark(x + 6, y + 6), "finder corner {x},{y}");
        }
    }

    #[test]
    fn different_urls_produce_different_matrices() {
        let a = matrix("http://10.0.0.2:1/#pair=AAAAAA").unwrap();
        let b = matrix("http://10.0.0.2:1/#pair=BBBBBB").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn out_of_range_lookups_are_light_rather_than_a_panic() {
        let matrix = matrix("copie").unwrap();
        assert!(!matrix.dark(matrix.width(), matrix.width()));
    }
}
