use super::*;
use parquet::{
    basic::Compression,
    data_type::{ByteArray, ByteArrayType, Int64Type},
    file::{properties::WriterProperties, writer::SerializedFileWriter},
    schema::parser::parse_message_type,
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn archive(path: &Path, parts: &[(&str, &[u8])]) -> Result<()> {
    let mut zip = ZipWriter::new(File::create(path)?);
    for (name, bytes) in parts {
        zip.start_file(*name, SimpleFileOptions::default())?;
        zip.write_all(bytes)?;
    }
    zip.finish()?;
    Ok(())
}

#[test]
fn xlsx_and_xlsm_stream_sparse_coordinates_from_the_chosen_sheet() -> Result<()> {
    let dir = fixture_dir();
    let ctrl = control();
    for name in ["multi.xlsx", "multi.xlsm"] {
        let path = dir.path().join(name);
        archive(&path, &[
            ("_rels/.rels", br#"<Relationships><Relationship Id="rId1" Target="xl/workbook.xml"
                Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"/></Relationships>"#),
            ("xl/workbook.xml", br#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <sheets><sheet name="Cover" sheetId="1" r:id="rId1"/>
                <sheet name="Orders" sheetId="2" r:id="rId2"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", br#"<Relationships>
                <Relationship Id="rId1" Target="worksheets/sheet1.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"/>
                <Relationship Id="rId2" Target="worksheets/sheet2.xml" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet"/>
                </Relationships>"#),
            ("xl/sharedStrings.xml", br#"<sst count="1" uniqueCount="1"><si><t>North &amp; East</t></si></sst>"#),
            ("xl/worksheets/sheet1.xml", br#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr">
                <is><t>Not this sheet</t></is></c></row></sheetData></worksheet>"#),
            ("xl/worksheets/sheet2.xml", br#"<worksheet><dimension ref="A1:XFD1048576"/><sheetData>
                <row r="1"><c r="A1" t="inlineStr"><is><t>Title</t></is></c></row>
                <row r="2"><c r="A2" t="inlineStr"><is><t>Region</t></is></c>
                <c r="B2" t="inlineStr"><is><t>Total</t></is></c></row>
                <row r="3"><c r="A3" t="s"><v>0</v></c><c r="B3"><f>1+2</f><v>3</v></c>
                <c r="C3" t="b"><v>1</v></c></row>
                <row r="1000000"><c r="B1000000"><v>17.5</v></c></row>
                <row r="1048576"><c r="XFD1048576"/></row>
                </sheetData></worksheet>"#),
        ])?;
        let mut source = Source::inspect(path, &ctrl)?;
        assert_eq!(source.sheet(), Some("Cover"));
        let Format::Book { selected, .. } = &mut source.format else {
            unreachable!()
        };
        *selected = 1;
        source.skip = 1;
        let data = Data::import(dir.path(), &source, &ctrl)?;
        assert_eq!(data.info.sheet.as_deref(), Some("Orders"));
        assert_eq!(data.info.fields[1].name, "Total");
        let page = data.page(0, &ctrl)?;
        assert_eq!(page.total, 2);
        assert_eq!(page.rows[0].cells, ["North & East", "3", "true"]);
        assert_eq!(page.rows[1].cells, ["", "17.5", ""]);
    }
    Ok(())
}

#[test]
fn ods_reads_numeric_and_string_cells() -> Result<()> {
    let dir = fixture_dir();
    let path = dir.path().join("expenses.ods");
    archive(&path, &[
        ("mimetype", b"application/vnd.oasis.opendocument.spreadsheet"),
        ("META-INF/manifest.xml", b"<manifest:manifest></manifest:manifest>"),
        ("content.xml", br#"<office:document-content><office:body><office:spreadsheet>
            <table:table table:name="Costs">
            <table:table-row><table:table-cell office:value-type="string"><text:p>Cost</text:p></table:table-cell></table:table-row>
            <table:table-row table:number-rows-repeated="2"><table:table-cell office:value-type="float" office:value="5.25"/></table:table-row>
            </table:table></office:spreadsheet></office:body></office:document-content>"#),
    ])?;
    let ctrl = control();
    let data = Data::import(dir.path(), &Source::inspect(path, &ctrl)?, &ctrl)?;
    assert_eq!(data.info.sheet.as_deref(), Some("Costs"));
    assert_eq!(data.info.fields[0].name, "Cost");
    assert_eq!(data.analyze(Study::default(), &ctrl)?.sum, 10.5);
    Ok(())
}

#[test]
fn legacy_xls_reads_biff8_values_in_a_compound_document() -> Result<()> {
    let dir = fixture_dir();
    let path = dir.path().join("legacy.xls");
    {
        let mut cfb = cfb::create(&path)?;
        let mut stream = cfb.create_stream("Workbook")?;
        let mut record = |kind: u16, body: &[u8]| -> std::io::Result<()> {
            stream.write_all(&kind.to_le_bytes())?;
            stream.write_all(&(body.len() as u16).to_le_bytes())?;
            stream.write_all(body)
        };
        record(0x0809, &[0, 6, 5, 0])?;
        // The sheet begins immediately after the workbook globals (28 bytes).
        record(0x0085, &[28, 0, 0, 0, 0, 0, 4, 0, b'D', b'a', b't', b'a'])?;
        record(0x000a, &[])?;
        record(0x0809, &[0, 6, 16, 0])?;
        record(0x0204, &[0, 0, 0, 0, 0, 0, 3, 0, 0, b'Q', b't', b'y'])?;
        let mut value = vec![1, 0, 0, 0, 0, 0];
        value.extend(13.5_f64.to_le_bytes());
        record(0x0203, &value)?;
        record(0x000a, &[])?;
    }
    let ctrl = control();
    let data = Data::import(dir.path(), &Source::inspect(path, &ctrl)?, &ctrl)?;
    assert_eq!(data.info.sheet.as_deref(), Some("Data"));
    assert_eq!(data.info.fields[0].name, "Qty");
    assert_eq!(data.cell(1, 0)?, "13.5");
    Ok(())
}

#[test]
fn xlsb_reads_binary_sheet_records() -> Result<()> {
    fn wide(bytes: &mut Vec<u8>, text: &str) {
        bytes.extend((text.encode_utf16().count() as u32).to_le_bytes());
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    }
    fn record(bytes: &mut Vec<u8>, kind: u16, body: &[u8]) {
        if kind > 127 {
            bytes.extend([0x80 | (kind as u8 & 127), (kind >> 7) as u8]);
        } else {
            bytes.push(kind as u8);
        }
        bytes.push(body.len() as u8);
        bytes.extend(body);
    }
    let dir = fixture_dir();
    let path = dir.path().join("binary.xlsb");
    let mut workbook = Vec::new();
    let mut bundle = vec![0, 0, 0, 0, 1, 0, 0, 0];
    wide(&mut bundle, "rId1");
    wide(&mut bundle, "Binary");
    record(&mut workbook, 0x83, &[]);
    record(&mut workbook, 0x8f, &[]);
    record(&mut workbook, 0x9c, &bundle);
    record(&mut workbook, 0x90, &[]);
    record(&mut workbook, 0x84, &[]);
    let mut sheet = Vec::new();
    let mut dim = [0u8; 16];
    dim[4] = 1;
    record(&mut sheet, 0x81, &[]);
    record(&mut sheet, 0x94, &dim);
    record(&mut sheet, 0x91, &[]);
    record(&mut sheet, 0, &0_u32.to_le_bytes());
    let mut label = vec![0u8; 8];
    wide(&mut label, "Profit");
    record(&mut sheet, 6, &label);
    record(&mut sheet, 0, &1_u32.to_le_bytes());
    let mut value = vec![0u8; 8];
    value.extend(7.25_f64.to_le_bytes());
    record(&mut sheet, 5, &value);
    record(&mut sheet, 0x92, &[]);
    record(&mut sheet, 0x82, &[]);
    archive(&path, &[
        ("xl/_rels/workbook.bin.rels", br#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.bin" Type="worksheet"/></Relationships>"#),
        ("xl/workbook.bin", &workbook),
        ("xl/worksheets/sheet1.bin", &sheet),
    ])?;
    let ctrl = control();
    let data = Data::import(dir.path(), &Source::inspect(path, &ctrl)?, &ctrl)?;
    assert_eq!(data.info.sheet.as_deref(), Some("Binary"));
    assert_eq!(data.info.fields[0].name, "Profit");
    assert_eq!(data.cell(1, 0)?, "7.25");
    Ok(())
}

#[test]
fn parquet_reads_compressed_row_groups_and_preserves_nulls_and_binary() -> Result<()> {
    let dir = fixture_dir();
    let ctrl = control();
    let path = dir.path().join("values.parquet");
    let schema = parse_message_type(
        "message values {
        REQUIRED BYTE_ARRAY city (UTF8);
        OPTIONAL INT64 total;
        REQUIRED BYTE_ARRAY bytes;
    }",
    )?;
    for codec in [
        Compression::UNCOMPRESSED,
        Compression::SNAPPY,
        Compression::GZIP(Default::default()),
        Compression::BROTLI(Default::default()),
        Compression::LZ4_RAW,
    ] {
        let props = WriterProperties::builder().set_compression(codec).build();
        let mut writer =
            SerializedFileWriter::new(File::create(&path)?, schema.clone().into(), props.into())?;
        for batch in [1, 2] {
            let mut group = writer.next_row_group()?;
            let mut names = group.next_column()?.unwrap();
            names.typed::<ByteArrayType>().write_batch(
                &["São", "Lyon", "York"].map(ByteArray::from),
                None,
                None,
            )?;
            names.close()?;
            let mut totals = group.next_column()?.unwrap();
            totals
                .typed::<Int64Type>()
                .write_batch(&[batch, -4], Some(&[1, 0, 1]), None)?;
            totals.close()?;
            let mut binary = group.next_column()?.unwrap();
            binary.typed::<ByteArrayType>().write_batch(
                &[b"\x00\xff".as_slice(), b"12", b"AB"].map(ByteArray::from),
                None,
                None,
            )?;
            binary.close()?;
            group.close()?;
        }
        writer.close()?;
        let source = Source::inspect(path.clone(), &ctrl)?;
        let data = Data::import(dir.path(), &source, &ctrl)?;
        assert_eq!(data.info.rows, 6);
        assert_eq!(data.info.fields[1].name, "total");
        let page = data.page(0, &ctrl)?;
        assert_eq!(page.rows[0].cells, ["São", "1", "0x00ff"]);
        assert_eq!(page.rows[1].cells, ["Lyon", "", "0x3132"]);
        assert_eq!(page.rows[3].cells, ["São", "2", "0x00ff"]);
        let report = data.analyze(
            Study {
                field: 1,
                group: None,
            },
            &ctrl,
        )?;
        assert_eq!((report.blanks, report.sum), (2, -5.));
    }
    Ok(())
}

#[test]
fn zstandard_parquet_decompresses_v1_and_keeps_v2_definition_levels() -> Result<()> {
    use parquet::{
        basic::Encoding,
        column::page::{CompressedPage, Page, PageWriter},
        file::{
            metadata::{
                ColumnChunkMetaData, FileMetaData, ParquetMetaData, ParquetMetaDataWriter,
                RowGroupMetaData,
            },
            writer::{SerializedPageWriter, TrackedWrite},
        },
        schema::types::SchemaDescriptor,
    };
    use ruzstd::encoding::{CompressionLevel, compress_to_vec};
    use std::sync::Arc;

    let dir = fixture_dir();
    let ctrl = control();
    let schema = parse_message_type("message values { OPTIONAL INT64 n; }")?;
    let descriptor = Arc::new(SchemaDescriptor::new(schema.into()));
    let path = dir.path().join("zstd.parquet");
    for v2 in [false, true] {
        let mut file = TrackedWrite::new(File::create(&path)?);
        file.write_all(b"PAR1")?;
        let levels = [3, 5]; // A bit-packed run: present, null, present.
        let numbers = [13_i64.to_le_bytes(), (-7_i64).to_le_bytes()].concat();
        let compress = |data: &[u8]| compress_to_vec(data, CompressionLevel::Fastest);
        let page = if v2 {
            Page::DataPageV2 {
                buf: [levels.as_slice(), &compress(&numbers)].concat().into(),
                num_values: 3,
                encoding: Encoding::PLAIN,
                num_nulls: 1,
                num_rows: 3,
                def_levels_byte_len: 2,
                rep_levels_byte_len: 0,
                is_compressed: true,
                statistics: None,
            }
        } else {
            let payload = [&2_u32.to_le_bytes()[..], &levels, &numbers].concat();
            Page::DataPage {
                buf: compress(&payload).into(),
                num_values: 3,
                encoding: Encoding::PLAIN,
                def_level_encoding: Encoding::RLE,
                rep_level_encoding: Encoding::RLE,
                statistics: None,
            }
        };
        let spec = SerializedPageWriter::new(&mut file)
            .write_page(CompressedPage::new(page, if v2 { 18 } else { 22 }))?;
        let column = ColumnChunkMetaData::builder(descriptor.column(0))
            .set_compression(Compression::ZSTD(Default::default()))
            .set_encodings(vec![Encoding::PLAIN, Encoding::RLE])
            .set_data_page_offset(spec.offset as i64)
            .set_total_compressed_size(spec.compressed_size as i64)
            .set_total_uncompressed_size(spec.uncompressed_size as i64)
            .set_num_values(3)
            .build()?;
        let group = RowGroupMetaData::builder(descriptor.clone())
            .set_num_rows(3)
            .set_total_byte_size(spec.uncompressed_size as i64)
            .add_column_metadata(column)
            .build()?;
        let meta = FileMetaData::new(1, 3, None, None, descriptor.clone(), None);
        let meta = ParquetMetaData::new(meta, vec![group]);
        ParquetMetaDataWriter::new_with_tracked(file, &meta).finish()?;
        let source = Source::inspect(path.clone(), &ctrl)?;
        let data = Data::import(dir.path(), &source, &ctrl)?;
        assert_eq!(data.cell(1, 0)?, "13");
        assert_eq!(data.cell(2, 0)?, "");
        assert_eq!(data.cell(3, 0)?, "-7");
    }
    Ok(())
}

#[test]
fn rejects_nested_and_truncated_parquet_before_indexing() -> Result<()> {
    let dir = fixture_dir();
    let path = dir.path().join("nested.parquet");
    let schema = parse_message_type("message values { OPTIONAL group x { REQUIRED INT32 y; } }")?;
    SerializedFileWriter::new(File::create(&path)?, schema.into(), Default::default())?.close()?;
    let error = Source::inspect(path.clone(), &control()).unwrap_err();
    assert!(error.to_string().contains("Nested"));
    fs::write(&path, b"PAR1bogus")?;
    assert!(Source::inspect(path, &control()).is_err());
    Ok(())
}
