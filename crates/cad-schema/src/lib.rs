//! Parse and revise .hcad documents without loading a geometry engine.
mod camera;
pub mod expr;
pub mod fields;
pub mod mesh;
pub mod model;
pub mod revise;

pub use camera::Camera;
pub use model::Model;

/// The geometry engine supplies its own cache and representation of a built part.
pub trait Builder {
    type Part;
    fn build(&self, model: &Model) -> anyhow::Result<Vec<Self::Part>>;
}

impl Model {
    pub fn build<B: Builder>(&self, builder: &B) -> anyhow::Result<Vec<B::Part>> {
        builder.build(self)
    }
}
