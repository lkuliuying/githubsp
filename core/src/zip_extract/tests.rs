use super::*;
use flate2::{write::DeflateEncoder, Compression};

fn u16s(out: &mut Vec<u8>, values: &[u16]) {
    for v in values {
        out.extend(v.to_le_bytes())
    }
}
fn u32s(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend(v.to_le_bytes())
    }
}
fn u64s(out: &mut Vec<u8>, values: &[u64]) {
    for v in values {
        out.extend(v.to_le_bytes())
    }
}

// 流式写入，长度和 CRC 只在数据描述符与中央目录中提供。
pub(crate) fn archive(names: &[&str], deflate: bool, large: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    let data = b"example contents";
    let crc = crc32fast::hash(data);
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).unwrap();
    let bytes = if deflate {
        encoder.finish().unwrap()
    } else {
        data.to_vec()
    };
    let compressed = bytes.len() as u32;
    let size = data.len() as u32;
    for name in names {
        let off = out.len() as u32;
        let common = [45, 8, if deflate { 8 } else { 0 }, 0, 0];
        u32s(&mut out, &[0x04034b50]);
        u16s(&mut out, &common);
        u32s(&mut out, &[0; 3]);
        u16s(&mut out, &[name.len() as u16, 0]);
        out.extend(name.as_bytes());
        out.extend(&bytes);
        u32s(&mut out, &[0x08074b50, crc]);
        if large {
            u64s(&mut out, &[compressed as u64, size as u64])
        } else {
            u32s(&mut out, &[compressed, size])
        }
        u32s(&mut dir, &[0x02014b50]);
        u16s(&mut dir, &[0x032d]);
        u16s(&mut dir, &common);
        let field = |v| if large { u32::MAX } else { v };
        u32s(&mut dir, &[crc, field(compressed), field(size)]);
        u16s(
            &mut dir,
            &[name.len() as u16, if large { 28 } else { 0 }, 0, 0, 0],
        );
        u32s(&mut dir, &[0, field(off)]);
        dir.extend(name.as_bytes());
        if large {
            u16s(&mut dir, &[1, 24]);
            u64s(&mut dir, &[size as u64, compressed as u64, off as u64]);
        }
    }
    let off = out.len();
    out.extend(&dir);
    let n = names.len() as u64;
    if large {
        let z = out.len() as u64;
        u32s(&mut out, &[0x06064b50]);
        u64s(&mut out, &[44]);
        u16s(&mut out, &[45, 45]);
        u64s(&mut out, &[0, n, n, dir.len() as u64, off as u64]);
        u32s(&mut out, &[0x07064b50, 0]);
        u64s(&mut out, &[z]);
        u32s(&mut out, &[1]);
    }
    u32s(&mut out, &[0x06054b50, 0]);
    if large {
        u32s(&mut out, &[u32::MAX; 3])
    } else {
        u16s(&mut out, &[n as u16, n as u16]);
        u32s(&mut out, &[dir.len() as u32, off as u32]);
    }
    u16s(&mut out, &[0]);
    out
}

#[test]
fn stored_deflated_zip64_descriptors_and_flatten() {
    for deflate in [false, true] {
        for large in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("input.zip");
            fs::write(
                &file,
                archive(&["v1/app.exe", "v1/bin/data"], deflate, large),
            )
            .unwrap();
            let target = tmp.path().join("output");
            let r = extract_zip_safely(&file, &target, Default::default()).unwrap();
            assert_eq!((r.files_extracted, r.total_bytes), (2, 32));
            for path in ["app.exe", "bin/data"] {
                assert_eq!(fs::read(target.join(path)).unwrap(), b"example contents");
            }
        }
    }
}

fn rejected(bytes: Vec<u8>, limits: ExtractLimits) {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("input.zip");
    fs::write(&file, bytes).unwrap();
    assert!(extract_zip_safely(&file, &tmp.path().join("output"), limits).is_err());
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
fn dangerous_paths_and_duplicates() {
    for name in [
        "",
        "../evil.exe",
        "a/./app",
        "a\\..\\bad",
        "/abs",
        "\\root",
        "C:bad",
        "D:/file",
        "a\0b",
        "aux.txt",
        "con",
        "a/PRN",
        "NUL",
        "COM9.exe",
        "lpt1",
        "file:stream",
        "x. ",
    ] {
        rejected(archive(&[name], false, false), Default::default());
    }
    rejected(
        archive(&["app.exe", "app.exe"], false, false),
        Default::default(),
    );
}

#[test]
fn corrupt_crc_encrypted_links_methods_and_bombs() {
    let bytes = archive(&["a.exe", "b.exe"], true, false);
    let central = bytes.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
    for (field, value) in [(16, 1), (8, 1), (10, 4), (41, 0xa0), (24, 31)] {
        let mut bad = bytes.clone();
        bad[central + field] ^= value;
        rejected(bad, Default::default());
    }
    rejected(
        bytes.clone(),
        ExtractLimits {
            max_entries: 1,
            ..Default::default()
        },
    );
    rejected(
        bytes,
        ExtractLimits {
            max_total_bytes: 31,
            ..Default::default()
        },
    );
}

#[test]
fn truncated_stream_and_invalid_input_preserve_existing_files() {
    let mut truncated = archive(&["a.exe"], true, false);
    let central = truncated
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .unwrap();
    truncated[central + 20] -= 1;
    rejected(truncated, Default::default());
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("app");
    fs::create_dir(&target).unwrap();
    fs::write(target.join("old"), b"keep").unwrap();
    let file = tmp.path().join("input.zip");
    let mut bad = archive(&["a.exe"], false, false);
    bad[35] ^= 1;
    fs::write(&file, bad).unwrap();
    assert!(extract_zip_safely(&file, &target, Default::default()).is_err());
    assert_eq!(fs::read(target.join("old")).unwrap(), b"keep");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
}
