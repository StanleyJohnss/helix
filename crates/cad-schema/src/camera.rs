use crate::mesh::{V, cross};

/// Where the viewer stands: degrees around z from the front, towards the right
/// side, and degrees above the ground.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub az: f64,
    pub el: f64,
}

impl Camera {
    pub const NAMES: [&'static str; 7] = ["iso", "front", "right", "back", "left", "top", "bottom"];

    /// A name, or `az,el` in degrees.
    pub fn parse(s: &str) -> Option<Self> {
        let (az, el) = match s {
            "iso" => (35.0, 30.0),
            "front" => (0.0, 0.0),
            "right" => (90.0, 0.0),
            "back" => (180.0, 0.0),
            "left" => (270.0, 0.0),
            "top" => (0.0, 90.0),
            "bottom" => (0.0, -90.0),
            _ => {
                let (az, el) = s.split_once(',')?;
                (az.trim().parse().ok()?, el.trim().parse().ok()?)
            }
        };
        (f64::is_finite(az) && (-90.0..=90.0).contains(&el)).then_some(Self { az, el })
    }

    /// Right, up and towards the viewer.
    pub fn axes(&self) -> [V; 3] {
        let (sa, ca) = crate::mesh::sin_cos(self.az);
        let (se, ce) = crate::mesh::sin_cos(self.el);
        let back = [sa * ce, -ca * ce, se];
        let right = [ca, sa, 0.0];
        [right, cross(back, right), back]
    }
}
