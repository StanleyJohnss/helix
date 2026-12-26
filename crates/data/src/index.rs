//! File offsets and row orders. Keep ordinary indexes in a single allocation.
//! Larger ones spill to an unnamed file and stay randomly accessible.
use anyhow::{Result, ensure};
use std::{
    fs::File,
    io::{BufWriter, Write},
    os::unix::fs::FileExt,
};

const MEMORY: usize = 16 << 20;

#[derive(Default)]
pub struct Builder {
    count: usize,
    values: Vec<u64>,
    file: Option<BufWriter<File>>,
}

impl Builder {
    pub fn len(&self) -> usize {
        self.count
    }

    pub fn push(&mut self, value: u64) -> Result<()> {
        if self.values.len() == MEMORY / 8 {
            let mut out = BufWriter::with_capacity(256 << 10, tempfile::tempfile()?);
            for item in std::mem::take(&mut self.values) {
                out.write_all(&item.to_ne_bytes())?;
            }
            self.file = Some(out);
        }
        if let Some(out) = &mut self.file {
            out.write_all(&value.to_ne_bytes())?;
        } else {
            self.values.push(value);
        }
        self.count += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<Index> {
        if let Some(out) = self.file {
            Ok(Index::File(out.into_inner()?, self.count))
        } else {
            Ok(Index::Memory(self.values.into_boxed_slice()))
        }
    }
}

pub enum Index {
    Memory(Box<[u64]>),
    File(File, usize),
}

impl Index {
    pub fn len(&self) -> usize {
        match self {
            Self::Memory(values) => values.len(),
            Self::File(_, count) => *count,
        }
    }

    pub fn weight(&self) -> usize {
        match self {
            Self::Memory(values) => values.len() * 8,
            Self::File(..) => 0,
        }
    }

    pub fn slice(&self, start: usize, count: usize) -> Result<Vec<u64>> {
        ensure!(
            start <= self.len() && count <= self.len() - start,
            "Invalid row range."
        );
        match self {
            Self::Memory(values) => Ok(values[start..start + count].to_vec()),
            Self::File(file, _) => {
                let mut bytes = vec![0; count * 8];
                file.read_exact_at(&mut bytes, start as u64 * 8)?;
                Ok(bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|&v| u64::from_ne_bytes(v))
                    .collect())
            }
        }
    }
}
