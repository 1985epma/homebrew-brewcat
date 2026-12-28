//! The logic of the Packages tab that needs no egui types: what is listed, what is selected, the list of things to
//! install, how a batch of brew commands turned out, and the small files brewcat keeps. Everything here is
//! unit-tested; the drawing code in `app` only shows it.
//!
//! One module per subject, all re-exported here so that the rest of the program says `gui::state::Model`.

mod askpass;
mod batch;
mod firstrun;
mod layout;
mod model;
mod rows;
#[cfg(test)]
mod tests;

pub use askpass::*;
pub use batch::*;
pub use firstrun::*;
pub use layout::*;
pub use model::*;
pub use rows::*;
