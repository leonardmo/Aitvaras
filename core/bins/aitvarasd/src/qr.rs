//! The pairing link as a QR code for a terminal (D9).

use qrcode::QrCode;
use qrcode::render::unicode::Dense1x2;

/// Two rows per character, light on dark like most terminals expect.
pub fn render(text: &str) -> String {
    match QrCode::new(text.as_bytes()) {
        Ok(code) => code
            .render::<Dense1x2>()
            .dark_color(Dense1x2::Light)
            .light_color(Dense1x2::Dark)
            .quiet_zone(true)
            .build(),
        Err(_) => String::from("(the link is too long for a QR code; paste it instead)"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_a_block_of_text() {
        let qr = super::render("aitvaras-pair:AAAA");
        assert!(qr.lines().count() > 10);
    }
}
