// Ported from the author's own panels for VIctory and Darner (their `hud.rs`): the palette.
//! What a painted panel is drawn from: the figures of the moment ([`Snapshot`]) and the palette.

/// The figures a painted panel is drawn from, taken every half second.
#[derive(Clone)]
pub(super) struct Snapshot {
    /// The title's frame rate, its frame time and the 1 % low's rate.
    pub(super) fps: f64,
    pub(super) frame_ms: f64,
    pub(super) low1_fps: f64,
    /// Frame generation: frames shown for each of the title's (0: off), and whether it is AMD's.
    pub(super) generation: (u32, bool),
    /// The frames a second the screen shows (generated ones included).
    pub(super) screen_fps: f64,
    /// Dedicated GPU VRAM `(used_bytes, budget_bytes)` when known.
    pub(super) vram: Option<(u64, u64)>,
    /// Whether any frame counts yet (until then the figures show "--").
    pub(super) counted: bool,
    pub(super) height: u32,
}

// Vespera's evening palette (sRGB 0..255), as the launcher's: ivory, amber, coral.
pub(super) const O_WHITE: [u8; 3] = [255, 248, 241];
pub(super) const O_LABEL: [u8; 3] = [214, 208, 222];
pub(super) const O_GLOW: [u8; 3] = [255, 188, 141];
pub(super) const O_AMBER: [u8; 3] = [255, 183, 77];
pub(super) const O_CORAL: [u8; 3] = [255, 122, 112];
