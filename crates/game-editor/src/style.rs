//! Colours and sizes from the theme's tokens (no literal colours in the panels).
use egui::Color32;
use solidcraft_theme::Tokens;

/// The tokens of the current theme.
pub(crate) fn tokens() -> Tokens {
    Tokens::get()
}

/// `c` at `alpha` (0..=1) of its opacity.
pub(crate) fn faded(c: Color32, alpha: f32) -> Color32 {
    c.gamma_multiply(alpha.clamp(0.0, 1.0))
}
