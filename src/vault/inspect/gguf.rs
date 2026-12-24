//! Narrow GGUF v3 layout inspection. Read descriptors exactly, then seek over
//! the declared tensor ranges. No read-ahead into weights or template execution.
//! Layout: https://github.com/ggml-org/ggml/blob/master/docs/gguf.md
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
};

const HEADER_LIMIT: u64 = 16 * 1024 * 1024;
const PADDING_LIMIT: u64 = 1024 * 1024;
const STRING_LIMIT: u64 = 1024 * 1024;
const ITEM_LIMIT: u64 = 1024 * 1024;
const TENSOR_LIMIT: u64 = 16_384;
const KEY_LIMIT: u64 = 4096;
const ALIGNMENT_LIMIT: u64 = 4096;

type Check<T> = Result<T, &'static str>;

struct Header {
    file: File,
    len: u64,
    pos: u64,
    items_left: u64,
}

fn exact(file: &mut File, bytes: &mut [u8]) -> Check<()> {
    file.read_exact(bytes).map_err(|err| match err.kind() {
        ErrorKind::UnexpectedEof => "truncated",
        _ => "read_failed",
    })
}

impl Header {
    fn read(&mut self, bytes: &mut [u8]) -> Check<()> {
        // Every read is at most STRING_LIMIT, and pos is bounded by HEADER_LIMIT.
        self.pos = self
            .pos
            .checked_add(bytes.len() as u64)
            .ok_or("unsupported_limit")?;
        if self.pos > HEADER_LIMIT {
            return Err("unsupported_limit");
        }
        if self.pos > self.len {
            return Err("truncated");
        }
        exact(&mut self.file, bytes)
    }

    fn u32(&mut self) -> Check<u32> {
        let mut bytes = [0; 4];
        self.read(&mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self) -> Check<u64> {
        let mut bytes = [0; 8];
        self.read(&mut bytes)?;
        Ok(u64::from_le_bytes(bytes))
    }

    fn string(&mut self, limit: u64, invalid: &'static str) -> Check<String> {
        let size = self.u64()?;
        if size > STRING_LIMIT {
            return Err("unsupported_limit");
        }
        if size > limit {
            return Err(invalid);
        }
        let end = self.pos.checked_add(size).ok_or("unsupported_limit")?;
        if end > HEADER_LIMIT {
            return Err("unsupported_limit");
        }
        if end > self.len {
            return Err("truncated");
        }
        let mut bytes = vec![0; size as usize];
        self.read(&mut bytes)?;
        String::from_utf8(bytes).map_err(|_| invalid)
    }

    fn value(&mut self, kind: u32) -> Check<()> {
        let (kind, count) = if kind == 9 {
            let element = self.u32()?;
            if element == 9 {
                return Err("unsupported_nested_array");
            }
            let count = self.u64()?;
            self.items_left = self
                .items_left
                .checked_sub(count)
                .ok_or("unsupported_limit")?;
            (element, count)
        } else {
            (kind, 1)
        };
        let width = match kind {
            0 | 1 | 7 => 1,
            2 | 3 => 2,
            4..=6 => 4,
            10..=12 => 8,
            8 => {
                for _ in 0..count {
                    self.string(STRING_LIMIT, "invalid_metadata")?;
                }
                return Ok(());
            }
            _ => return Err("unsupported_metadata_type"),
        };
        // Scalar arrays have at most ITEM_LIMIT members of at most eight bytes.
        let mut left = (count * width) as usize;
        let mut buffer = [0; 4096];
        while left > 0 {
            let n = left.min(buffer.len());
            self.read(&mut buffer[..n])?;
            if kind == 7 && buffer[..n].iter().any(|&b| b > 1) {
                return Err("invalid_metadata");
            }
            left -= n;
        }
        Ok(())
    }

    fn metadata(&mut self, count: u64) -> Check<(u64, Option<(String, String)>)> {
        let mut keys = BTreeSet::new();
        let mut alignment = 32;
        let mut template_info = None;
        for _ in 0..count {
            let key = self.string(65_535, "invalid_metadata")?;
            if key.is_empty()
                || !key.bytes().all(|b| b.is_ascii_graphic())
                || !keys.insert(key.clone())
            {
                return Err("invalid_metadata");
            }
            let kind = self.u32()?;
            match key.as_str() {
                "general.alignment" => {
                    if kind != 4 {
                        return Err("invalid_alignment");
                    }
                    alignment = u64::from(self.u32()?);
                    if alignment == 0 || !alignment.is_multiple_of(8) {
                        return Err("invalid_alignment");
                    }
                    if alignment > ALIGNMENT_LIMIT {
                        return Err("unsupported_limit");
                    }
                }
                "tokenizer.chat_template" => {
                    if kind != 8 {
                        return Err("invalid_metadata");
                    }
                    let template = self.string(STRING_LIMIT, "invalid_metadata")?;
                    let digest = crate::integrity::hex(&Sha256::digest(template.as_bytes()));
                    template_info = Some((digest, template));
                }
                name if name.starts_with("tokenizer.chat_template") => {
                    return Err("unsupported_named_templates");
                }
                _ => self.value(kind)?,
            }
        }
        Ok((alignment, template_info))
    }

    fn tensors(&mut self, count: u64, alignment: u64) -> Check<Vec<(u64, u64)>> {
        let mut names = BTreeSet::new();
        let mut ranges = Vec::new();
        for _ in 0..count {
            let name = self.string(64, "invalid_tensor")?;
            if name.is_empty() || name.contains('\0') || !names.insert(name) {
                return Err("invalid_tensor");
            }
            let rank = self.u32()?;
            if rank == 0 {
                return Err("invalid_tensor");
            }
            if rank > 4 {
                return Err("unsupported_rank");
            }
            let mut dims = [1_u64; 4];
            for dim in &mut dims[..rank as usize] {
                *dim = self.u64()?;
                if *dim == 0 {
                    return Err("invalid_tensor");
                }
            }
            let (block, bytes) = block_layout(self.u32()?)?;
            if !dims[0].is_multiple_of(block) {
                return Err("invalid_tensor");
            }
            dims[0] /= block;
            let size = dims
                .into_iter()
                .try_fold(bytes, u64::checked_mul)
                .ok_or("invalid_tensor")?;
            let offset = self.u64()?;
            if !offset.is_multiple_of(alignment) {
                return Err("invalid_alignment");
            }
            let end = offset.checked_add(size).ok_or("invalid_tensor")?;
            ranges.push((offset, end));
        }
        ranges.sort_unstable();
        Ok(ranges)
    }
}

// (elements, bytes) per block from ggml/src/ggml-common.h static size assertions.
fn block_layout(kind: u32) -> Check<(u64, u64)> {
    Ok(match kind {
        0 | 26 => (1, 4),      // F32, I32
        1 | 25 | 30 => (1, 2), // F16, I16, BF16
        24 => (1, 1),          // I8
        27 | 28 => (1, 8),     // I64, F64
        2 => (32, 18),         // Q4_0
        3 => (32, 20),         // Q4_1
        6 => (32, 22),         // Q5_0
        7 => (32, 24),         // Q5_1
        8 => (32, 34),         // Q8_0
        9 => (32, 36),         // Q8_1
        10 => (256, 84),       // Q2_K
        11 => (256, 110),      // Q3_K
        12 => (256, 144),      // Q4_K
        13 => (256, 176),      // Q5_K
        14 => (256, 210),      // Q6_K
        15 => (256, 292),      // Q8_K
        _ => return Err("unsupported_tensor_type"),
    })
}

fn aligned(pos: u64, alignment: u64) -> Check<u64> {
    pos.checked_next_multiple_of(alignment)
        .ok_or("invalid_tensor")
}

fn padding(file: &mut File, start: u64, end: u64, left: &mut u64) -> Check<()> {
    let len = end - start;
    if len == 0 {
        return Ok(());
    }
    *left = left.checked_sub(len).ok_or("unsupported_limit")?;
    file.seek(SeekFrom::Start(start))
        .map_err(|_| "read_failed")?;
    let mut buf = [0; ALIGNMENT_LIMIT as usize];
    let bytes = buf.get_mut(..len as usize).ok_or("unsupported_limit")?;
    exact(file, bytes)?;
    if bytes.iter().any(|&b| b != 0) {
        return Err("nonzero_padding");
    }
    Ok(())
}

pub(super) fn inspect(file: File, len: u64) -> Result<Option<(String, String)>, &'static str> {
    let mut header = Header {
        file,
        len,
        pos: 0,
        items_left: ITEM_LIMIT,
    };
    header.file.rewind().map_err(|_| "read_failed")?;
    let mut magic = [0; 4];
    header.read(&mut magic)?;
    if &magic != b"GGUF" {
        return Err("unsupported_format");
    }
    if header.u32()? != 3 {
        return Err("unsupported_version");
    }
    let tensors = header.u64()?;
    let keys = header.u64()?;
    if tensors > TENSOR_LIMIT || keys > KEY_LIMIT {
        return Err("unsupported_limit");
    }
    if tensors == 0 {
        return Err("unsupported_no_tensors");
    }
    let (alignment, digest) = header.metadata(keys)?;
    let ranges = header.tensors(tensors, alignment)?;
    let base = aligned(header.pos, alignment)?;
    let available = len.checked_sub(base).ok_or("truncated")?;
    let mut left = PADDING_LIMIT;
    padding(&mut header.file, header.pos, base, &mut left)?;
    let mut previous = 0;
    for (start, end) in ranges {
        if start < previous {
            return Err("overlapping_tensors");
        }
        if start != aligned(previous, alignment)? {
            return Err("unexplained_bytes");
        }
        if end > available {
            return Err("truncated");
        }
        padding(&mut header.file, base + previous, base + start, &mut left)?;
        previous = end;
    }
    // Some writers pad the last tensor as well. Only a complete zero fill
    // up to the next boundary can be explained this way.
    if previous != available {
        if aligned(previous, alignment)? != available {
            return Err("unexplained_bytes");
        }
        padding(&mut header.file, base + previous, len, &mut left)?;
    }
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn check(data: &[u8]) -> Check<Option<String>> {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(data).unwrap();
        inspect(file, data.len() as u64).map(|opt| opt.map(|(digest, _)| digest))
    }

    fn header(tensors: u64, keys: u64) -> Vec<u8> {
        let mut data = b"GGUF".to_vec();
        data.extend(3_u32.to_le_bytes());
        data.extend(tensors.to_le_bytes());
        data.extend(keys.to_le_bytes());
        data
    }

    fn string(data: &mut Vec<u8>, text: &str) {
        data.extend((text.len() as u64).to_le_bytes());
        data.extend(text.as_bytes());
    }

    fn key(data: &mut Vec<u8>, text: &str, kind: u32) {
        string(data, text);
        data.extend(kind.to_le_bytes());
    }

    fn tensor(data: &mut Vec<u8>, name: &str, dims: &[u64], kind: u32, offset: u64) {
        string(data, name);
        data.extend((dims.len() as u32).to_le_bytes());
        for dim in dims {
            data.extend(dim.to_le_bytes());
        }
        data.extend(kind.to_le_bytes());
        data.extend(offset.to_le_bytes());
    }

    fn pair(offset: u64) -> Vec<u8> {
        let mut data = header(2, 1);
        key(&mut data, "general.alignment", 4);
        data.extend(24_u32.to_le_bytes());
        tensor(&mut data, "second", &[2], 1, offset);
        tensor(&mut data, "first", &[3], 0, 0);
        data.resize(data.len().next_multiple_of(24), 0);
        data.extend([9; 12]);
        data.extend([0; 12]);
        data.extend([8; 4]);
        data
    }

    #[test]
    fn legal_non_power_of_two_alignment_and_out_of_order_descriptors() {
        let mut data = pair(24);
        assert_eq!(check(&data), Ok(None));
        let base = data.len() - 28;
        for offset in [base - 1, base + 12] {
            data[offset] = 1;
            assert_eq!(check(&data), Err("nonzero_padding"));
            data[offset] = 0;
        }
        data.extend([0; 20]);
        assert_eq!(check(&data), Ok(None));
        data[base + 47] = 1;
        assert_eq!(check(&data), Err("nonzero_padding"));
        data.push(0);
        assert_eq!(check(&data), Err("unexplained_bytes"));
    }

    #[test]
    fn refuses_overlaps_gaps_bad_offsets_and_short_inputs() {
        assert_eq!(check(&pair(0)), Err("overlapping_tensors"));
        assert_eq!(check(&pair(48)), Err("unexplained_bytes"));
        assert_eq!(check(&pair(8)), Err("invalid_alignment"));
        let data = pair(24);
        for n in 0..data.len() {
            assert_eq!(check(&data[..n]), Err("truncated"), "length {n}");
        }
    }

    #[test]
    fn quantized_rows_must_be_whole_and_sizes_must_fit() {
        for (kind, width, bytes) in [(8, 32, 34), (12, 256, 144), (14, 256, 210)] {
            for (dim, expected) in [(width, Ok(None)), (width / 2, Err("invalid_tensor"))] {
                let mut data = header(1, 0);
                tensor(&mut data, "a", &[dim, 2], kind, 0);
                data.resize(data.len().next_multiple_of(32) + 2 * bytes, 0);
                assert_eq!(check(&data), expected);
            }
        }
        let mut data = header(1, 0);
        tensor(&mut data, "a", &[u64::MAX, 2], 0, 0);
        assert_eq!(check(&data), Err("invalid_tensor"));
        let mut data = header(1, 0);
        tensor(&mut data, "a", &[16], 0, u64::MAX - 31);
        assert_eq!(check(&data), Err("invalid_tensor"));
    }

    #[test]
    fn hashes_only_the_exact_default_template_and_rejects_ambiguous_metadata() {
        let mut data = header(1, 2);
        key(&mut data, "tokenizer.chat_template", 8);
        string(&mut data, "abc");
        for (name, reason) in [
            ("tokenizer.chat_template", "invalid_metadata"),
            ("tokenizer.chat_template.alt", "unsupported_named_templates"),
            ("tokenizer.chat_templates", "unsupported_named_templates"),
        ] {
            let mut duplicate = data.clone();
            key(&mut duplicate, name, 8);
            string(&mut duplicate, "other");
            assert_eq!(check(&duplicate), Err(reason));
        }
        key(&mut data, "tokenizer.ggml.tokens", 9);
        data.extend(8_u32.to_le_bytes());
        data.extend(2_u64.to_le_bytes());
        string(&mut data, "one");
        string(&mut data, "two");
        tensor(&mut data, "a", &[1], 0, 0);
        data.resize(data.len().next_multiple_of(32) + 4, 0);
        assert_eq!(
            check(&data).unwrap().as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[test]
    fn refuses_excessive_counts_before_allocating_and_counts_arrays_together() {
        for data in [header(u64::MAX, 0), header(1, KEY_LIMIT + 1)] {
            assert_eq!(check(&data), Err("unsupported_limit"));
        }
        let mut data = header(1, 1);
        key(&mut data, "tokenizer.chat_template", 8);
        data.extend(u64::MAX.to_le_bytes());
        assert_eq!(check(&data), Err("unsupported_limit"));
        let mut data = header(1, 2);
        for (name, count) in [("x", 1), ("y", ITEM_LIMIT)] {
            key(&mut data, name, 9);
            data.extend(0_u32.to_le_bytes());
            data.extend(count.to_le_bytes());
            data.push(1);
        }
        assert_eq!(check(&data), Err("unsupported_limit"));
    }

    #[test]
    fn rejects_ambiguous_metadata_before_reading_weights() {
        assert_eq!(check(b"fake"), Err("unsupported_format"));
        assert_eq!(check(&header(0, 0)), Err("unsupported_no_tensors"));
        for (name, kind, reason) in [
            ("", 2, "invalid_metadata"),
            ("hidden\0key", 6, "invalid_metadata"),
            ("general.alignment", 5, "invalid_alignment"),
            ("tokenizer.chat_template", 3, "invalid_metadata"),
            ("unknown", 15, "unsupported_metadata_type"),
        ] {
            let mut data = header(1, 1);
            key(&mut data, name, kind);
            assert_eq!(check(&data), Err(reason));
        }
        for (alignment, reason) in [
            (0_u32, "invalid_alignment"),
            (7, "invalid_alignment"),
            (8192, "unsupported_limit"),
        ] {
            let mut data = header(1, 1);
            key(&mut data, "general.alignment", 4);
            data.extend(alignment.to_le_bytes());
            assert_eq!(check(&data), Err(reason));
        }
        let mut data = header(1, 1);
        key(&mut data, "nested", 9);
        data.extend(9_u32.to_le_bytes());
        assert_eq!(check(&data), Err("unsupported_nested_array"));
        let mut data = header(1, 4);
        for (i, kind) in [2, 5, 11, 7].into_iter().enumerate() {
            key(&mut data, &format!("array.{i}"), 9);
            data.extend((kind as u32).to_le_bytes());
            data.extend(1_u64.to_le_bytes());
            data.extend(vec![0; [2, 4, 8, 1][i]]);
        }
        tensor(&mut data, "a", &[1], 0, 0);
        data.resize(data.len().next_multiple_of(32) + 4, 0);
        assert_eq!(check(&data), Ok(None));
        let mut data = header(1, 1);
        key(&mut data, "bool", 7);
        data.push(2);
        assert_eq!(check(&data), Err("invalid_metadata"));
    }

    #[test]
    fn refuses_invalid_shapes_and_duplicate_tensor_names() {
        for (name, dims, kind, reason) in [
            ("", &[1_u64][..], 0, "invalid_tensor"),
            ("a\0b", &[1], 0, "invalid_tensor"),
            ("a", &[], 0, "invalid_tensor"),
            ("b", &[1, 0], 0, "invalid_tensor"),
            ("c", &[1; 5], 0, "unsupported_rank"),
            ("d", &[1], 1000, "unsupported_tensor_type"),
        ] {
            let mut data = header(1, 0);
            tensor(&mut data, name, dims, kind, 0);
            assert_eq!(check(&data), Err(reason));
        }
        let mut data = header(2, 0);
        for offset in [0, 32] {
            tensor(&mut data, "same", &[1], 0, offset);
        }
        assert_eq!(check(&data), Err("invalid_tensor"));
    }

    #[test]
    fn refuses_truncated_string_before_allocation_and_rejects_duplicate_key_early() {
        let mut oversized = header(1, 1);
        oversized.extend((1_000_000_u64).to_le_bytes());
        assert_eq!(check(&oversized), Err("invalid_metadata"));

        let mut truncated = header(1, 1);
        truncated.extend((4_096_u64).to_le_bytes());
        assert_eq!(check(&truncated), Err("truncated"));

        let mut dup = header(1, 2);
        key(&mut dup, "custom.key", 4);
        dup.extend(1_u32.to_le_bytes());
        string(&mut dup, "custom.key");
        assert_eq!(check(&dup), Err("invalid_metadata"));
    }
}
