//! The look of Hyrust's web app, as reusable egui pieces.
//!
//! egui has no CSS, so everything `apps/web/src/controls.css` and the theme
//! tokens in `styles.css` describe is drawn here by hand, with the same
//! numbers: sizes in CSS pixels are egui points, colours are the same hex
//! values, transitions have the same durations and easing. A page is built
//! from these pieces and does not restyle them, as in the web app.
//!
//! * [`tokens`]: the theme (light and dark, the accent pairs) and
//!   `color-mix`.
//! * [`text`]: the font (Segoe UI Variable, as a browser on Windows picks
//!   for the web app) with real weights, and laying text out.
//! * [`paint`]: gradients, shadows, focus rings, transitions.
//! * [`shader`]: effects written in WGSL (gradients worked out per pixel,
//!   foil, whatever a page or the card mode needs), drawn inside the
//!   interface.
//! * [`icon`]: the web app's SVG icons, drawn from the same path data.
//! * [`chrome`]: the app frame's pieces: rail, tabs, pills, chips, tag
//!   colours, tooltips, toasts and progress bars.
//! * [`menu`]: the context menu, for anything that has one.
//! * [`page`]: what a page is made of: sections, the tag list, thumbnail
//!   cells, status pills, dialogs.
//! * [`scroll`]: a page that scrolls, fading to nothing at its top and
//!   bottom as the web's mask does.
//! * [`backdrop`]: the animated squares behind the connection pages.
//! * [`booru`]: the booru's own look: its themes, monospace font and
//!   pieces. Not re-exported here: its names would clash with these.
//! * [`connect`]: the pieces of the two connection pages (the management
//!   app's card and the booru's sign-in box).
//! * [`widgets`]: buttons, fields, the segmented control, checkboxes,
//!   sliders, dropdowns, cards.

pub mod backdrop;
pub mod booru;
pub mod chrome;
pub mod connect;
pub mod icon;
pub mod effects;
pub mod lightwave;
pub mod menu;
pub mod page;
pub mod scroll;
pub mod paint;
pub mod shader;
pub mod text;
pub mod tokens;
pub mod widgets;
pub mod wheel;

pub use tokens::{Accent, Mode, Tokens, tokens};
pub use chrome::*;
pub use menu::*;
pub use page::*;
pub use widgets::*;
