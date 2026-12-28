//! Which parts of the Packages tab fit in a window this wide.

/// What the Packages tab needs side by side, in points. The table is resizable, so its columns keep their width when
/// the window shrinks: a side panel only fits if the table still gets its whole width next to it, otherwise the
/// table would be drawn over the panel.
pub mod room {
    /// The table at its starting column widths (the columns in `App::table` plus the space between them).
    pub const TABLE: f32 = 610.0;
    /// The details panel (300 wide by default) with its margins.
    pub const DETAILS: f32 = 310.0;
    /// The category list (190 wide by default) with its margins.
    pub const CATEGORIES: f32 = 200.0;
}

/// Which parts of the Packages tab fit in a window this wide (the width of the tab, not of the window).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackagesLayout {
    /// The category list as a side panel. Narrower: a drop-down next to the filters.
    pub side_categories: bool,
    /// The details panel. Narrower: hidden (the row menu still has the actions).
    pub details: bool,
}

impl PackagesLayout {
    /// The category list is the first to go, then the details panel; the table is always there, whole.
    pub fn for_width(width: f32) -> PackagesLayout {
        let details = width >= room::TABLE + room::DETAILS;
        PackagesLayout { side_categories: details && width >= room::TABLE + room::DETAILS + room::CATEGORIES, details }
    }
}
