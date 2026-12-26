//! Seeded damage to real files: every importer must answer, with a mesh that
//! holds together or an error. `cargo test -p helix-cad --test fuzz -- --ignored`
//! runs the long form.
mod common;
// Keep the original CAD random generator so old importer cases replay.
#[allow(dead_code)]
#[path = "../../../scripts/fuzz.rs"]
mod fuzz;

use common::*;
use helix_cad::{
    export::{glb, step, stl, threemf},
    import::{Format, Limits, import_with},
    mesh::Pose,
};
use std::io::{Cursor, Read, Write};

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

const WORDS: [&str; 24] = [
    "0",
    "1",
    "-1",
    "4294967295",
    "18446744073709551615",
    "1e308",
    "-1e308",
    "NaN",
    "inf",
    "1e-320",
    "#1",
    "#999999",
    "(",
    ")",
    ",",
    "'",
    "\"",
    "<",
    "/>",
    ".F.",
    "$",
    "{}",
    "[0]",
    " ",
];

fn damage(data: &mut Vec<u8>, random: &mut Random) {
    for _ in 0..1 + random.below(6) {
        let n = data.len().max(1);
        let at = random.below(n).min(data.len());
        let span = (1 + random.below(64)).min(data.len() - at);
        match random.below(7) {
            0 if at < data.len() => data[at] ^= 1 << random.below(8),
            1 => data.truncate(at.max(n / 2)),
            2 => {
                data.drain(at..at + span);
            }
            3 => {
                let word = WORDS[random.below(WORDS.len())];
                data.splice(at..at + span.min(word.len()), word.bytes());
            }
            // A number for a number, which keeps the file readable.
            4 => {
                let digit = |b: &u8| b.is_ascii_digit();
                if let Some(start) = data[at..].iter().position(digit).map(|i| at + i) {
                    let end = data[start..]
                        .iter()
                        .position(|b| !digit(b))
                        .map_or(data.len(), |i| start + i);
                    let word = WORDS[random.below(11)];
                    data.splice(start..end, word.bytes());
                }
            }
            5 => {
                let from = random.below(n).min(data.len());
                let copy = data[from..(from + span).min(data.len())].to_vec();
                data.splice(at..at, copy);
            }
            _ if at + 4 <= data.len() => {
                let value = [0, 1, 255, 1 << 16, u32::MAX][random.below(5)];
                data[at..at + 4].copy_from_slice(&value.to_le_bytes());
            }
            _ => {}
        }
    }
}

/// Damages the model inside, so that the ZIP around it stays readable.
fn damage_model(bytes: &[u8], random: &mut Random) -> Vec<u8> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).unwrap();
        let mut data = vec![];
        file.read_to_end(&mut data).unwrap();
        if file.name().unwrap() != "[Content_Types].xml" && random.below(4) > 0 {
            damage(&mut data, random);
        }
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        out.start_file(file.name().unwrap(), options).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn samples() -> Vec<(Format, Vec<u8>)> {
    let (a, b) = (bored(), hollow());
    let pla = material("pla");
    let items = [
        item("a", &a, Pose::IDENTITY, &pla),
        item("b", &b, Pose::shift([30.0, 0.0, 0.0]), &pla),
    ];
    let mut out = vec![
        (Format::Stl, stl(&items[..1]).unwrap()),
        (Format::Stl, b"solid s\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid s\n".to_vec()),
        (Format::ThreeMf, threemf(&items, None).unwrap()),
        (Format::Gltf, glb(&items).unwrap()),
        (Format::Gltf, br#"{"asset":{"version":"2.0"},"nodes":[{"mesh":0,"children":[1]},{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"mode":5}]}],"accessors":[{"bufferView":0,"componentType":5126,"count":4,"type":"VEC3"}],"bufferViews":[{"buffer":0,"byteLength":48,"byteStride":12}],"buffers":[{"byteLength":48,"uri":"data:x;base64,AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAAAAAAAAAAAAAIA/"}]}"#.to_vec()),
        (Format::Obj, b"o a\nv 0 0 0\nv 2 0 0\nv 2 2 0\nv 1 1 0\nv 0 2 0\ng g\nf 1 2 3 4 5\nf -1//1 -2//1 -3//1\n".to_vec()),
        (Format::Step, step(&items, "x").unwrap().bytes),
    ];
    let faceted: Vec<_> = items
        .iter()
        .take(1)
        .map(|i| helix_cad::export::Item { brep: None, ..*i })
        .collect();
    out.push((Format::Step, step(&faceted, "x").unwrap().bytes));
    for solid in assorted() {
        let item = item("s", &solid, Pose::IDENTITY, &pla);
        out.push((Format::Step, step(&[item], "x").unwrap().bytes));
    }
    out
}

fn run(rounds: Option<usize>) {
    let limits = Limits {
        triangles: 100_000,
        unpacked: 8 << 20,
        ..Limits::default()
    };
    let samples = samples();
    let check = |n: usize, round: u64| {
        let (format, sample) = &samples[n];
        let seed = 0x9e37_79b9_7f4a_7c15u64
            .wrapping_mul((n as u64 * 1_000_000).wrapping_add(round).wrapping_add(1));
        let mut random = Random(seed);
        let data = if *format == Format::ThreeMf && random.below(4) > 0 {
            damage_model(sample, &mut random)
        } else {
            let mut data = sample.clone();
            damage(&mut data, &mut random);
            data
        };
        let result = std::panic::catch_unwind(|| import_with(&data, *format, &limits))
            .unwrap_or_else(|_| panic!("{format:?}, sample {n}, round {round} panicked"));
        let Ok(bodies) = result else { return };
        for body in bodies {
            let mesh = body.mesh;
            assert_eq!(mesh.face.len(), mesh.triangles.len());
            assert!(mesh.face.iter().all(|&f| (f as usize) < mesh.faces.len()));
            let points = mesh.positions.len();
            assert!(
                mesh.triangles
                    .iter()
                    .flatten()
                    .all(|&i| (i as usize) < points)
            );
            assert!(mesh.positions.iter().flatten().all(|x| x.is_finite()));
            assert!(body.pose.0.iter().flatten().all(|x| x.is_finite()));
        }
    };
    if let Some(count) = rounds {
        for n in 0..samples.len() {
            for round in 0..count {
                check(n, round as u64);
            }
        }
    } else {
        fuzz::run(|seed, _| {
            check(
                (seed % samples.len() as u64) as usize,
                150 + seed / samples.len() as u64,
            )
        });
    }
}

#[test]
fn damaged_files() {
    run(Some(150));
}

#[test]
#[ignore]
fn fuzz_damaged_files() {
    if std::env::var_os("HELIX_FUZZ_SEEDS").is_some() {
        run(None);
    } else {
        run(Some(20_000));
    }
}
