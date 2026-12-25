//! Parametric solids: the `.hcad` document, exact booleans, print checks,
//! exports, load and motion estimates, and pictures. The crate turns text
//! into geometry and never touches files, versions or permissions.
pub mod blend;
pub mod expr;
pub mod fields;
pub mod mesh;
pub mod model;
pub mod shapes;
pub mod sketch;
pub mod solid;

pub use mesh::{Mesh, Pose};
pub use model::Model;
