use parquet::{
    basic::Compression,
    bloom_filter::Sbbf,
    column::page::{Page, PageMetadata, PageReader},
    errors::{ParquetError, Result},
    file::{
        metadata::{ParquetMetaData, ParquetMetaDataReader, RowGroupMetaData},
        reader::{FileReader, RowGroupReader},
        serialized_reader::SerializedPageReader,
    },
    record::reader::RowIter,
    schema::types::Type,
};
use ruzstd::decoding::StreamingDecoder;
use std::{
    fs::File,
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(super) struct Reader {
    file: Arc<File>,
    meta: ParquetMetaData,
    cancel: Arc<AtomicBool>,
}

impl Reader {
    pub fn new(file: File, cancel: Arc<AtomicBool>) -> Result<Self> {
        let meta = ParquetMetaDataReader::new().parse_and_finish(&file)?;
        Ok(Self {
            file: Arc::new(file),
            meta,
            cancel,
        })
    }
}

impl FileReader for Reader {
    fn metadata(&self) -> &ParquetMetaData {
        &self.meta
    }

    fn num_row_groups(&self) -> usize {
        self.meta.num_row_groups()
    }

    fn get_row_group(&self, i: usize) -> Result<Box<dyn RowGroupReader + '_>> {
        Ok(Box::new(Group {
            reader: self,
            meta: self.meta.row_group(i),
        }))
    }

    fn get_row_iter(&self, projection: Option<Type>) -> Result<RowIter<'_>> {
        RowIter::from_file(projection, self)
    }
}

struct Group<'a> {
    reader: &'a Reader,
    meta: &'a RowGroupMetaData,
}

impl RowGroupReader for Group<'_> {
    fn metadata(&self) -> &RowGroupMetaData {
        self.meta
    }

    fn num_columns(&self) -> usize {
        self.meta.num_columns()
    }

    fn get_column_bloom_filter(&self, _: usize) -> Option<&Sbbf> {
        None
    }

    fn get_row_iter(&self, projection: Option<Type>) -> Result<RowIter<'_>> {
        RowIter::from_row_group(projection, self)
    }

    fn get_column_page_reader(&self, i: usize) -> Result<Box<dyn PageReader>> {
        let column = self.meta.column(i);
        let zstd = matches!(column.compression(), Compression::ZSTD(_));
        // The crate's built-in Zstd codec needs a native C toolchain. Ask
        // its page parser for the original payload, then decode it in Rust.
        let raw;
        let metadata = if zstd {
            raw = column
                .clone()
                .into_builder()
                .set_compression(Compression::UNCOMPRESSED)
                .build()?;
            &raw
        } else {
            column
        };
        let inner = SerializedPageReader::new(
            self.reader.file.clone(),
            metadata,
            self.meta.num_rows().try_into()?,
            None,
        )?;
        Ok(Box::new(Pages {
            inner,
            zstd,
            cancel: self.reader.cancel.clone(),
        }))
    }
}

struct Pages {
    inner: SerializedPageReader<File>,
    zstd: bool,
    cancel: Arc<AtomicBool>,
}

impl Iterator for Pages {
    type Item = Result<Page>;

    fn next(&mut self) -> Option<Self::Item> {
        self.get_next_page().transpose()
    }
}

impl PageReader for Pages {
    fn get_next_page(&mut self) -> Result<Option<Page>> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(ParquetError::General("Cancelled".into()));
        }
        let mut page = self.inner.get_next_page()?;
        if self.zstd
            && let Some(page) = &mut page
        {
            decode(page)?;
        }
        Ok(page)
    }

    fn peek_next_page(&mut self) -> Result<Option<PageMetadata>> {
        self.inner.peek_next_page()
    }

    fn skip_next_page(&mut self) -> Result<()> {
        self.inner.skip_next_page()
    }
}

fn decode(page: &mut Page) -> Result<()> {
    const LIMIT: usize = 64 * 1024 * 1024;
    let (buf, prefix) = match page {
        Page::DataPage { buf, .. } | Page::DictionaryPage { buf, .. } => (buf, 0),
        Page::DataPageV2 {
            is_compressed: false,
            ..
        } => return Ok(()),
        // V2 levels precede the compressed values and are never compressed.
        Page::DataPageV2 {
            buf,
            def_levels_byte_len,
            rep_levels_byte_len,
            ..
        } => (
            buf,
            *def_levels_byte_len as usize + *rep_levels_byte_len as usize,
        ),
    };
    if prefix > buf.len() || prefix > LIMIT {
        return Err(ParquetError::General(
            "Invalid Zstandard page levels.".into(),
        ));
    }
    let mut compressed = &buf[prefix..];
    let mut output = buf[..prefix].to_vec();
    while !compressed.is_empty() {
        let mut decoder = StreamingDecoder::new_with_max_window_size(compressed, LIMIT as u64)
            .map_err(|e| ParquetError::General(format!("Invalid Zstandard page: {e}")))?;
        let available = LIMIT - output.len();
        decoder
            .by_ref()
            .take(available as u64 + 1)
            .read_to_end(&mut output)?;
        if output.len() > LIMIT {
            return Err(ParquetError::General(
                "Zstandard page exceeds 64 MiB.".into(),
            ));
        }
        if let Some(expected) = decoder.decoder.get_checksum_from_data()
            && decoder.decoder.get_calculated_checksum() != Some(expected)
        {
            return Err(ParquetError::General("Invalid Zstandard checksum.".into()));
        }
        compressed = decoder.into_inner();
    }
    *buf = output.into();
    Ok(())
}
