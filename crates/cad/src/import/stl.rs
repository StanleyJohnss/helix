use super::{Body, Budget, IDENTITY, Soup, surface};
use anyhow::{Context, Result, bail, ensure};

pub(super) fn read(bytes: &[u8], budget: &mut Budget) -> Result<Vec<Body>> {
    let count = bytes
        .get(80..84)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let expected = count.and_then(|n| n.checked_mul(50)?.checked_add(84));
    // Many binary files start with "solid" too: the length decides first.
    if expected != Some(bytes.len()) && is_text(bytes) {
        return text(bytes, budget);
    }
    let (Some(count), Some(expected)) = (count, expected) else {
        bail!("This is not an STL file.");
    };
    ensure!(
        expected <= bytes.len(),
        "The STL file is cut short, or is not an STL file."
    );
    budget.triangles(count)?;
    let mut soup = Soup::default();
    for record in bytes[84..expected].as_chunks::<50>().0 {
        let mut corners = [0; 3];
        for (corner, at) in corners.iter_mut().zip([12, 24, 36]) {
            let p = [0, 4, 8].map(|i| {
                let b = &record[at + i..at + i + 4];
                f64::from(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            });
            *corner = soup.vertex(p)?;
        }
        soup.triangle(corners, 0);
    }
    if soup.triangles.is_empty() {
        return Ok(vec![]);
    }
    Ok(vec![soup.body(
        "mesh".into(),
        &IDENTITY,
        vec![surface()],
    )?])
}

fn is_text(bytes: &[u8]) -> bool {
    let start = bytes.trim_ascii_start();
    let head = &start[..start.len().min(4096)];
    start.starts_with(b"solid")
        && !head.contains(&0)
        && [&b"facet"[..], b"endsolid"]
            .iter()
            .any(|word| head.windows(word.len()).any(|w| w == *word))
}

fn text(bytes: &[u8], budget: &mut Budget) -> Result<Vec<Body>> {
    let text = String::from_utf8_lossy(bytes);
    let mut bodies = vec![];
    let mut soup = Soup::default();
    let mut corners = vec![];
    let (mut name, mut open) = (String::new(), false);
    for line in text.lines() {
        let line = line.trim();
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        match word {
            "solid" => {
                ensure!(!open, "The text STL has a solid inside a solid.");
                (name, open) = (rest.trim().chars().take(200).collect(), true);
            }
            "vertex" => {
                let mut numbers = rest.split_whitespace().map(str::parse::<f64>);
                let mut next = || numbers.next().context("A vertex is missing a number.");
                let p = [next()??, next()??, next()??];
                ensure!(corners.len() < 3, "An STL facet has over three corners.");
                corners.push(soup.vertex(p)?);
            }
            "endfacet" => {
                let &[a, b, c] = corners.as_slice() else {
                    bail!("An STL facet does not have three corners.");
                };
                budget.triangles(1)?;
                soup.triangle([a, b, c], 0);
                corners.clear();
            }
            "endsolid" => {
                // Corner numbers belong to the soup that ends here.
                ensure!(corners.is_empty(), "An STL facet is not closed.");
                open = false;
                let done = std::mem::take(&mut soup);
                if !done.triangles.is_empty() {
                    budget.part(&bodies)?;
                    let name = if name.is_empty() { "mesh" } else { &name };
                    bodies.push(done.body(name.into(), &IDENTITY, vec![surface()])?);
                }
            }
            _ => {}
        }
    }
    ensure!(!open && corners.is_empty(), "The text STL is cut short.");
    Ok(bodies)
}
