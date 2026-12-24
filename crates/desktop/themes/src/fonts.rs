//! The bundled faces (SIL OFL 1.1): `assets/fonts`, see its README.
//!
//! The default UI font is "Inter" and the default code font "JetBrains Mono".
//! The app registers these at start-up and the visual harness shapes from the
//! same bytes, so text renders the same on a machine without them installed.

/// Inter Regular (400), upright.
pub const INTER_REGULAR: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Regular.ttf");
/// Inter Italic (400).
pub const INTER_ITALIC: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Italic.ttf");
/// Inter Medium (500).
pub const INTER_MEDIUM: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Medium.ttf");
/// Inter SemiBold (600).
pub const INTER_SEMIBOLD: &[u8] = include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf");
/// Inter Bold (700).
pub const INTER_BOLD: &[u8] = include_bytes!("../../../../assets/fonts/Inter-Bold.ttf");

/// JetBrains Mono Regular (400), for code.
pub const JETBRAINS_MONO_REGULAR: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Regular.ttf");
/// JetBrains Mono Medium (500).
pub const JETBRAINS_MONO_MEDIUM: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Medium.ttf");
/// JetBrains Mono Bold (700).
pub const JETBRAINS_MONO_BOLD: &[u8] =
    include_bytes!("../../../../assets/fonts/JetBrainsMono-Bold.ttf");

/// Every bundled face, in the order the app registers them.
pub const BUNDLED_FACES: &[&[u8]] = &[
    INTER_REGULAR,
    INTER_ITALIC,
    INTER_MEDIUM,
    INTER_SEMIBOLD,
    INTER_BOLD,
    JETBRAINS_MONO_REGULAR,
    JETBRAINS_MONO_MEDIUM,
    JETBRAINS_MONO_BOLD,
];
