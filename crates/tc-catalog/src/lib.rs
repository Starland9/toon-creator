//! Model catalog of Toon Creator: models and prices as data, not code.
//!
//! Loads and validates the embedded catalog (`catalog/models.json`) merged with an optional
//! workspace override, ignoring invalid entries with a warning, resolves the default model per
//! capability, and turns a model's `Pricing` into an estimated cost in `UsdMicros`.

pub mod estimate;
pub mod load;
pub mod model;

pub use estimate::{EstimateInput, estimate};
pub use load::{Catalog, CatalogSource, CatalogWarning};
pub use model::{
    DEFAULT_ESTIMATED_OUTPUT_TOKENS, DEFAULT_MAX_WAIT_S, ModelLicense, ModelLimits, ModelSpec,
    ModelSpecError, Pricing,
};
