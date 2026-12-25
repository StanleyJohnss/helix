use super::{Item, check, triangles};
use crate::mesh::{cross, sub, unit};
use anyhow::Result;

/// Binary STL of the parts where their poses put them. STL has no parts, so
/// several become one list of triangles.
pub fn stl(items: &[Item]) -> Result<Vec<u8>> {
    check(items)?;
    // The header must not start with "solid", which marks a text STL.
    let mut out = b"helix-cad binary STL, millimetres".to_vec();
    out.resize(84, 0);
    let mut count = 0u32;
    for item in items {
        let points: Vec<[f32; 3]> = item
            .mesh
            .positions
            .iter()
            .map(|&p| item.pose.point(p).map(|x| x as f32))
            .collect();
        for (_, t) in triangles(item.mesh) {
            let corners = t.map(|i| points[i as usize]);
            // From the rounded corners, so that a reader computes the same.
            let [a, b, c] = corners.map(|p| p.map(f64::from));
            let normal = unit(cross(sub(b, a), sub(c, a))).map(|x| x as f32);
            for x in [normal, corners[0], corners[1], corners[2]]
                .into_iter()
                .flatten()
            {
                out.extend(x.to_le_bytes());
            }
            out.extend([0, 0]);
            count += 1;
        }
    }
    out[80..84].copy_from_slice(&count.to_le_bytes());
    Ok(out)
}
