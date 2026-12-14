//! \file
//! \brief Graphics base: fonts, text layout, painter abstraction, micro digits.

pub mod canvas;
pub mod icons;
pub mod micro;
pub mod paint;
#[cfg(all(feature = "preview", not(target_arch = "wasm32")))]
pub mod preview;
pub mod text;
pub mod widgets;

pub use paint::Painter;
pub use text::Font;

pub const SCREEN_W: i16 = 296;
pub const SCREEN_H: i16 = 128;
