use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const REQUIRED_UI_SYMBOLS: &[char] = &[
    '\u{00B7}', // · middle dot
    '\u{00D7}', // × multiplication sign
    '\u{2013}', // – en dash
    '\u{2014}', // — em dash
    '\u{2022}', // • bullet
    '\u{2039}', // ‹ single left-pointing angle quotation mark
    '\u{203A}', // › single right-pointing angle quotation mark
    '\u{20B1}', // ₱ peso sign
    '\u{2192}', // → rightwards arrow
    '\u{2264}', // ≤ less-than or equal to
];

struct TrueTypeCmap {
    data: Vec<u8>,
    format12_offset: Option<usize>,
    format4_offset: Option<usize>,
}

impl TrueTypeCmap {
    fn parse(data: Vec<u8>) -> Result<Self, String> {
        let num_tables = read_u16(&data, 4).ok_or("truncated sfnt header")? as usize;
        let mut cmap_offset = None;

        for idx in 0..num_tables {
            let record_offset = 12 + idx * 16;
            let tag = data
                .get(record_offset..record_offset + 4)
                .ok_or("truncated table directory")?;
            if tag == b"cmap" {
                let offset = read_u32(&data, record_offset + 8)
                    .ok_or("truncated cmap table record")? as usize;
                cmap_offset = Some(offset);
                break;
            }
        }

        let cmap_start = cmap_offset.ok_or("missing cmap table")?;
        let encoding_count =
            read_u16(&data, cmap_start + 2).ok_or("truncated cmap header")? as usize;

        let mut format12_offset = None;
        let mut format4_offset = None;

        for idx in 0..encoding_count {
            let rec = cmap_start + 4 + idx * 8;
            let platform_id = read_u16(&data, rec).ok_or("truncated cmap encoding record")?;
            let encoding_id = read_u16(&data, rec + 2).ok_or("truncated cmap encoding record")?;
            let rel_offset =
                read_u32(&data, rec + 4).ok_or("truncated cmap encoding record")? as usize;

            let is_unicode = platform_id == 0
                || (platform_id == 3 && (encoding_id == 1 || encoding_id == 10));
            if !is_unicode {
                continue;
            }

            let subtable_offset = cmap_start
                .checked_add(rel_offset)
                .ok_or("cmap subtable offset overflow")?;
            let format =
                read_u16(&data, subtable_offset).ok_or("truncated cmap subtable header")?;

            match format {
                12 if format12_offset.is_none() => format12_offset = Some(subtable_offset),
                4 if format4_offset.is_none() => format4_offset = Some(subtable_offset),
                _ => {}
            }
        }

        if format12_offset.is_none() && format4_offset.is_none() {
            return Err("no Unicode Format 12 or Format 4 cmap subtable found".to_string());
        }

        Ok(Self {
            data,
            format12_offset,
            format4_offset,
        })
    }

    fn glyph_id(&self, ch: char) -> Option<u32> {
        let cp = u32::from(ch);
        if let Some(offset) = self.format12_offset {
            return self.lookup_format12(offset, cp);
        }
        if let Some(offset) = self.format4_offset {
            return self.lookup_format4(offset, cp);
        }
        None
    }

    fn lookup_format12(&self, subtable: usize, cp: u32) -> Option<u32> {
        let num_groups = read_u32(&self.data, subtable + 12)? as usize;
        let groups_start = subtable + 16;

        let mut low = 0usize;
        let mut high = num_groups;
        while low < high {
            let mid = low + (high - low) / 2;
            let group_offset = groups_start + mid * 12;
            let start_code = read_u32(&self.data, group_offset)?;
            let end_code = read_u32(&self.data, group_offset + 4)?;
            if cp < start_code {
                high = mid;
            } else if cp > end_code {
                low = mid + 1;
            } else {
                let start_glyph = read_u32(&self.data, group_offset + 8)?;
                let gid = start_glyph.checked_add(cp - start_code)?;
                return (gid != 0).then_some(gid);
            }
        }
        None
    }

    fn lookup_format4(&self, subtable: usize, cp: u32) -> Option<u32> {
        let code = u16::try_from(cp).ok()?;
        let length = read_u16(&self.data, subtable + 2)? as usize;
        let subtable_end = subtable.checked_add(length)?;
        if subtable_end > self.data.len() {
            return None;
        }

        let seg_count_x2 = read_u16(&self.data, subtable + 6)? as usize;
        if seg_count_x2 == 0 || !seg_count_x2.is_multiple_of(2) {
            return None;
        }
        let seg_count = seg_count_x2 / 2;

        let end_codes_start = subtable + 14;
        let start_codes_start = end_codes_start + seg_count_x2 + 2;
        let id_deltas_start = start_codes_start + seg_count_x2;
        let id_range_offsets_start = id_deltas_start + seg_count_x2;

        for idx in 0..seg_count {
            let end_code = read_u16(&self.data, end_codes_start + idx * 2)?;
            if code > end_code {
                continue;
            }
            let start_code = read_u16(&self.data, start_codes_start + idx * 2)?;
            if code < start_code {
                return None;
            }

            let id_delta = read_u16(&self.data, id_deltas_start + idx * 2)?;
            let range_offset_pos = id_range_offsets_start + idx * 2;
            let id_range_offset = read_u16(&self.data, range_offset_pos)?;

            let gid = if id_range_offset == 0 {
                code.wrapping_add(id_delta)
            } else {
                let glyph_index_pos = range_offset_pos
                    .checked_add(id_range_offset as usize)?
                    .checked_add(usize::from(code - start_code) * 2)?;
                if glyph_index_pos + 2 > subtable_end {
                    return None;
                }
                let raw_gid = read_u16(&self.data, glyph_index_pos)?;
                if raw_gid == 0 {
                    0
                } else {
                    raw_gid.wrapping_add(id_delta)
                }
            };

            return (gid != 0).then_some(u32::from(gid));
        }

        None
    }
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(bytes))
}

fn read_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/ui lives two levels under workspace root")
        .to_path_buf()
}

fn load_bundled_cmap() -> TrueTypeCmap {
    let font_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/fonts/AdwaitaSans-Regular.ttf");
    let bytes = fs::read(&font_path).unwrap_or_else(|err| {
        panic!(
            "failed to read bundled font at {}: {err}",
            font_path.display()
        )
    });
    TrueTypeCmap::parse(bytes).expect("bundled AdwaitaSans-Regular.ttf should have a valid cmap")
}

fn collect_source_files(dir: &Path, out: &mut BTreeSet<PathBuf>) {
    let entries = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read directory {}: {err}", dir.display()));
    for entry in entries {
        let entry = entry.expect("valid directory entry");
        let path = entry.path();
        if path.is_dir() {
            collect_source_files(&path, out);
        } else if matches!(
            path.extension().and_then(|ext| ext.to_str()),
            Some("rs" | "slint")
        ) {
            out.insert(path);
        }
    }
}

#[test]
fn bundled_font_includes_sil_ofl_license() {
    let license_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/fonts/OFL.txt");
    let text = fs::read_to_string(&license_path).unwrap_or_else(|err| {
        panic!(
            "failed to read bundled font license at {}: {err}",
            license_path.display()
        )
    });
    assert!(
        text.contains("SIL OPEN FONT LICENSE"),
        "expected OFL.txt to contain the SIL Open Font License text"
    );
}

#[test]
fn bundled_font_covers_required_ui_symbols_and_rejects_missing_glyphs() {
    let cmap = load_bundled_cmap();

    for &ch in REQUIRED_UI_SYMBOLS {
        let gid = cmap.glyph_id(ch);
        assert!(
            gid.is_some(),
            "required UI symbol {:?} (U+{:04X}) is missing from AdwaitaSans-Regular.ttf",
            ch,
            u32::from(ch)
        );
        if let Some(format4) = cmap.format4_offset {
            assert_eq!(
                cmap.lookup_format4(format4, u32::from(ch)),
                gid,
                "Format 4 and Format 12 cmap subtables disagreed on {:?} (U+{:04X})",
                ch,
                u32::from(ch)
            );
        }
    }

    // Confirm the cmap guard rejects U+2715 MULTIPLICATION X ('✕'), which was replaced by close.svg.
    assert_eq!(
        cmap.glyph_id('\u{2715}'),
        None,
        "expected U+2715 ('✕') to be absent from AdwaitaSans-Regular.ttf"
    );
    if let Some(format4) = cmap.format4_offset {
        assert_eq!(cmap.lookup_format4(format4, 0x2715), None);
    }
}

#[test]
fn bundled_font_covers_all_non_ascii_chars_in_source_and_slint_files() {
    let cmap = load_bundled_cmap();
    let root = workspace_root();

    let scan_roots = [
        root.join("crates/core/src"),
        root.join("crates/ui/src"),
        root.join("crates/ui/ui"),
    ];

    let mut files = BTreeSet::new();
    for dir in &scan_roots {
        collect_source_files(dir, &mut files);
    }
    assert!(
        !files.is_empty(),
        "expected source and Slint files under workspace crates"
    );

    let mut missing = Vec::new();
    for file in files {
        let content = fs::read_to_string(&file)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
        let rel = file.strip_prefix(&root).unwrap_or(&file);

        for (line_idx, line) in content.lines().enumerate() {
            for ch in line.chars().filter(|ch| !ch.is_ascii()) {
                if cmap.glyph_id(ch).is_none() {
                    missing.push(format!(
                        "{}:{} — {:?} (U+{:04X})",
                        rel.display(),
                        line_idx + 1,
                        ch,
                        u32::from(ch)
                    ));
                }
            }
        }
    }

    assert!(
        missing.is_empty(),
        "found non-ASCII characters without a glyph in AdwaitaSans-Regular.ttf:\n{}",
        missing.join("\n")
    );
}
