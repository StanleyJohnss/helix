//! Bounded reading of an untrusted package and rewriting that copies every
//! untouched part byte for byte.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    io::{BufReader, Cursor, Read, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const ENTRIES: usize = 10_000;
pub const PART: u64 = 768 * 1024 * 1024;
const TOTAL: u64 = 1024 * 1024 * 1024;

pub struct Package<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    /// Lower-case part name to entry index. Part names ignore case.
    names: BTreeMap<String, usize>,
}

impl<'a> Package<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        let mut archive =
            ZipArchive::new(Cursor::new(bytes)).context("This file is not a readable workbook.")?;
        ensure!(archive.len() <= ENTRIES, "The package has too many parts.");
        let (mut names, mut total) = (BTreeMap::new(), 0u64);
        for index in 0..archive.len() {
            let entry = archive.by_index_raw(index)?;
            total = total.saturating_add(entry.size());
            ensure!(
                entry.size() <= PART && total <= TOTAL,
                "The workbook is too large when unpacked."
            );
            names.insert(entry.name()?.to_ascii_lowercase(), index);
        }
        Ok(Self { archive, names })
    }

    pub fn has(&self, name: &str) -> bool {
        self.names.contains_key(&name.to_ascii_lowercase())
    }

    /// Lower-case names of the XML parts that contain `piece`.
    pub fn parts(&self, piece: &str) -> Vec<String> {
        let wanted = |n: &&String| n.contains(piece) && n.ends_with(".xml");
        self.names.keys().filter(wanted).cloned().collect()
    }

    /// Streams a part. The declared size is not trusted, so reading is capped.
    pub fn stream(&mut self, name: &str) -> Result<BufReader<Box<dyn Read + '_>>> {
        let Some(&index) = self.names.get(&name.to_ascii_lowercase()) else {
            bail!("The workbook is missing {name}.")
        };
        let entry: Box<dyn Read + '_> = Box::new(self.archive.by_index(index)?.take(PART));
        Ok(BufReader::with_capacity(64 * 1024, entry))
    }

    /// Where a part lies in the file, and whether it is packed.
    pub fn locate(&mut self, name: &str) -> Result<(std::ops::Range<usize>, bool)> {
        let Some(&index) = self.names.get(&name.to_ascii_lowercase()) else {
            bail!("The workbook is missing {name}.")
        };
        let entry = self.archive.by_index_raw(index)?;
        let packed = match entry.compression() {
            zip::CompressionMethod::Stored => false,
            zip::CompressionMethod::Deflated => true,
            other => bail!("The workbook uses {other} compression."),
        };
        let start = usize::try_from(entry.data_start().context("Missing ZIP part offset")?)?;
        let end = start.checked_add(usize::try_from(entry.compressed_size())?);
        Ok((start..end.context("A part is cut off.")?, packed))
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.stream(name)?.read_to_end(&mut out)?;
        Ok(out)
    }

    /// `None` removes a part.
    pub fn rewrite(&mut self, changed: &BTreeMap<String, Option<Vec<u8>>>) -> Result<Vec<u8>> {
        let changed: BTreeMap<String, &Option<Vec<u8>>> = changed
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..self.archive.len() {
            let entry = self.archive.by_index_raw(index)?;
            match changed.get(&entry.name()?.to_ascii_lowercase()) {
                None => writer.raw_copy_file(entry)?,
                Some(None) => {}
                Some(Some(data)) => {
                    writer.start_file(entry.name()?, options(data.len()))?;
                    writer.write_all(data)?;
                }
            }
        }
        Ok(writer.finish()?.into_inner())
    }
}

fn options(size: usize) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(size as u64 >= u32::MAX as u64)
}

pub fn pack(parts: &[(String, String)]) -> Result<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        writer.start_file(name.as_str(), options(data.len()))?;
        writer.write_all(data.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}
