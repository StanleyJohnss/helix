//! Validate the framing of PLAIN variable-length fields on decoded pages.
//! The Parquet 60.3 reader checks the value size after reading its four-byte
//! prefix, but assumes the prefix itself is present, including on skip.
use parquet::{
    basic::Encoding,
    column::page::{Page, PageMetadata, PageReader},
    errors::{ParquetError, Result},
    schema::types::ColumnDescPtr,
};

pub(super) struct StringPages {
    pub inner: Box<dyn PageReader>,
    pub column: ColumnDescPtr,
}

fn incomplete() -> ParquetError {
    ParquetError::EOF("Incomplete Parquet byte array.".into())
}

fn field(bytes: &[u8]) -> Result<&[u8]> {
    let (length, body) = bytes.split_first_chunk::<4>().ok_or_else(incomplete)?;
    body.get(u32::from_le_bytes(*length) as usize..)
        .ok_or_else(incomplete)
}

impl StringPages {
    fn checked(&self, page: Option<Page>) -> Result<Option<Page>> {
        let Some(page) = page else { return Ok(None) };
        if !page.is_dictionary_page() && page.encoding() != Encoding::PLAIN {
            return Ok(Some(page));
        }
        let mut data = page.buffer().as_ref();
        let count = page.num_values() as usize;
        let expected = match &page {
            Page::DictionaryPage { .. } => Some(count),
            Page::DataPageV2 {
                rep_levels_byte_len,
                def_levels_byte_len,
                num_nulls,
                ..
            } => {
                let offset = *rep_levels_byte_len as usize + *def_levels_byte_len as usize;
                data = data.get(offset..).ok_or_else(incomplete)?;
                Some(
                    count
                        .checked_sub(*num_nulls as usize)
                        .ok_or_else(incomplete)?,
                )
            }
            Page::DataPage {
                rep_level_encoding,
                def_level_encoding,
                ..
            } => {
                let levels = [
                    (self.column.max_rep_level(), rep_level_encoding),
                    (self.column.max_def_level(), def_level_encoding),
                ];
                for (max, encoding) in levels {
                    if max == 0 {
                        continue;
                    }
                    data = match encoding {
                        Encoding::RLE => field(data)?,
                        #[expect(deprecated)]
                        Encoding::BIT_PACKED => {
                            let width = max.ilog2() as usize + 1;
                            data.get((count * width).div_ceil(8)..)
                                .ok_or_else(incomplete)?
                        }
                        _ => {
                            return Err(ParquetError::General(
                                "Invalid Parquet level encoding.".into(),
                            ));
                        }
                    };
                }
                // V1 counts nulls too. Leave definition-level decoding to the reader.
                (self.column.max_def_level() == 0).then_some(count)
            }
        };
        let mut actual = 0;
        while !data.is_empty() {
            data = field(data)?;
            actual += 1;
        }
        if actual > count || expected.is_some_and(|n| actual != n) {
            return Err(incomplete());
        }
        Ok(Some(page))
    }
}

impl Iterator for StringPages {
    type Item = Result<Page>;

    fn next(&mut self) -> Option<Self::Item> {
        self.get_next_page().transpose()
    }
}

// Preserve offset-index seeks and deferred dictionaries. Only pages the
// caller actually decodes need checking.
impl PageReader for StringPages {
    fn get_next_page(&mut self) -> Result<Option<Page>> {
        let page = self.inner.get_next_page()?;
        self.checked(page)
    }

    fn peek_next_page(&mut self) -> Result<Option<PageMetadata>> {
        self.inner.peek_next_page()
    }

    fn skip_next_page(&mut self) -> Result<()> {
        self.inner.skip_next_page()
    }

    fn at_record_boundary(&mut self) -> Result<bool> {
        self.inner.at_record_boundary()
    }

    fn supports_deferred_dictionary(&self) -> bool {
        self.inner.supports_deferred_dictionary()
    }

    fn take_deferred_dictionary(&mut self) -> Result<Option<Page>> {
        let page = self.inner.take_deferred_dictionary()?;
        self.checked(page)
    }
}
