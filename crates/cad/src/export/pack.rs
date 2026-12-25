//! Parts side by side on a print bed, in rows, the deepest first.
use super::{Item, check};
use crate::mesh::{Bounds, Pose};
use anyhow::{Result, bail, ensure};

/// A printer's build volume and the space to leave between parts, mm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bed {
    pub width: f64,
    pub depth: f64,
    pub height: f64,
    pub gap: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// Part to plate: the part lies on Z = 0 inside the bed.
    pub pose: Pose,
    pub plate: usize,
}

struct Row {
    plate: usize,
    y: f64,
    depth: f64,
    used: f64,
}

/// Lays every part out as it is modelled (its own Z up), turned a quarter
/// only when that is what makes it fit. What does not fit on one plate goes
/// to further plates. The answer is in the order of `items`.
pub fn arrange(items: &[Item], bed: &Bed) -> Result<Vec<Placed>> {
    check(items)?;
    ensure!(
        bed.width > 0.0 && bed.depth > 0.0 && bed.height > 0.0 && bed.gap >= 0.0,
        "The print bed needs a positive size and a gap of 0 or more."
    );
    let slack = 1e-6;
    let mut sizes = vec![];
    for item in items {
        let bounds = item.mesh.bounds();
        let size = bounds.size();
        let fits = |x: f64, y: f64| x <= bed.width + slack && y <= bed.depth + slack;
        let turned = !fits(size[0], size[1]);
        if (turned && !fits(size[1], size[0])) || size[2] > bed.height + slack {
            bail!(
                "Part \"{}\" is {:.1} × {:.1} × {:.1} mm and does not fit the {} × {} × {} mm bed.",
                item.name,
                size[0],
                size[1],
                size[2],
                bed.width,
                bed.depth,
                bed.height
            );
        }
        let turn = Pose::turn([0.0, 0.0, if turned { 90.0 } else { 0.0 }]);
        let b = Bounds::of(item.mesh.positions.iter().map(|&p| turn.point(p))).unwrap_or(bounds);
        sizes.push((turn, b));
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| {
        sizes[b].1.size()[1]
            .total_cmp(&sizes[a].1.size()[1])
            .then(a.cmp(&b))
    });
    let mut rows: Vec<Row> = vec![];
    // The depth taken on each plate.
    let mut plates: Vec<f64> = vec![];
    let mut placed = vec![
        Placed {
            pose: Pose::IDENTITY,
            plate: 0
        };
        items.len()
    ];
    for i in order {
        let (turn, bounds) = sizes[i];
        let [w, d, _] = bounds.size();
        let start = |row: &Row| {
            if row.used > 0.0 {
                row.used + bed.gap
            } else {
                0.0
            }
        };
        let row = rows
            .iter()
            .position(|r| d <= r.depth + slack && start(r) + w <= bed.width + slack)
            .unwrap_or_else(|| {
                let next = |used: f64| if used > 0.0 { used + bed.gap } else { 0.0 };
                let plate = plates
                    .iter()
                    .position(|&used| next(used) + d <= bed.depth + slack)
                    .unwrap_or_else(|| {
                        plates.push(0.0);
                        plates.len() - 1
                    });
                let y = next(plates[plate]);
                plates[plate] = y + d;
                rows.push(Row {
                    plate,
                    y,
                    depth: d,
                    used: 0.0,
                });
                rows.len() - 1
            });
        let row = &mut rows[row];
        let x = start(row);
        row.used = x + w;
        let shift = [x - bounds.min[0], row.y - bounds.min[1], -bounds.min[2]];
        placed[i] = Placed {
            pose: Pose::shift(shift).after(&turn),
            plate: row.plate,
        };
    }
    Ok(placed)
}

/// The poses [`arrange`] gives, with further plates to the right of the first.
pub(super) fn layout(items: &[Item], bed: &Bed) -> Result<Vec<Pose>> {
    Ok(arrange(items, bed)?
        .into_iter()
        .map(|p| {
            let x = p.plate as f64 * (bed.width + 20.0);
            Pose::shift([x, 0.0, 0.0]).after(&p.pose)
        })
        .collect())
}
