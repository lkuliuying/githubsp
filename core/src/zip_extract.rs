use crate::{
    error::{DownloadError, ErrorKind, Result},
    source::validate_filename,
};
use flate2::read::DeflateDecoder;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug)]
pub struct ExtractLimits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
}
impl Default for ExtractLimits {
    fn default() -> Self {
        Self {
            max_entries: 10_000,
            max_total_bytes: 4 * 1024 * 1024 * 1024,
        }
    }
}
#[derive(Debug, Default)]
pub struct ExtractReport {
    pub files_extracted: usize,
    pub total_bytes: u64,
}
struct Entry {
    name: String,
    path: PathBuf,
    directory: bool,
    flags: u16,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
}

fn invalid(msg: &str) -> DownloadError {
    DownloadError::new(ErrorKind::Integrity, format!("ZIP 解压失败：{msg}"))
}
fn broken() -> DownloadError {
    invalid("目录或文件头损坏")
}
fn read<const N: usize>(f: &mut File) -> Result<[u8; N]> {
    let mut b = [0; N];
    f.read_exact(&mut b)?;
    Ok(b)
}
fn word(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes(b[i..i + 2].try_into().unwrap())
}
fn dword(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}
fn qword(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

fn directory(f: &mut File) -> Result<(u64, u64, u64)> {
    let len = f.metadata()?.len();
    let start = len.saturating_sub(22 + 65535);
    f.seek(SeekFrom::Start(start))?;
    let mut tail = vec![0; (len - start) as usize];
    f.read_exact(&mut tail)?;
    let i = tail
        .windows(22)
        .enumerate()
        .rev()
        .find(|(i, b)| dword(b, 0) == 0x06054b50 && i + 22 + word(b, 20) as usize == tail.len())
        .map(|(i, _)| i)
        .ok_or_else(broken)?;
    let end = start + i as u64;
    let e = &tail[i..];
    if dword(e, 4) != 0 || word(e, 8) != word(e, 10) {
        return Err(invalid("不支持分卷压缩包"));
    }
    let mut count = word(e, 10) as u64;
    let mut size = dword(e, 12) as u64;
    let mut offset = dword(e, 16) as u64;
    let mut boundary = end;
    if end >= 20 {
        f.seek(SeekFrom::Start(end - 20))?;
        let loc = read::<20>(f)?;
        if dword(&loc, 0) == 0x07064b50 {
            if dword(&loc, 4) != 0 || dword(&loc, 16) != 1 {
                return Err(invalid("不支持 ZIP64 分卷"));
            }
            boundary = qword(&loc, 8);
            f.seek(SeekFrom::Start(boundary))?;
            let z = read::<56>(f)?;
            if dword(&z, 0) != 0x06064b50
                || qword(&z, 4) < 44
                || boundary
                    .checked_add(12)
                    .and_then(|v| v.checked_add(qword(&z, 4)))
                    != Some(end - 20)
                || qword(&z, 16) != 0
                || qword(&z, 24) != qword(&z, 32)
            {
                return Err(broken());
            }
            count = qword(&z, 32);
            size = qword(&z, 40);
            offset = qword(&z, 48);
        }
    }
    if offset.checked_add(size) != Some(boundary) || count > size / 46 {
        return Err(broken());
    }
    Ok((offset, boundary, count))
}

// ZIP64 扩展仅按顺序保存中央目录中使用全 1 占位的字段。
fn zip64(mut extra: &[u8], fields: &mut [u64; 3]) -> Result<()> {
    while !extra.is_empty() {
        if extra.len() < 4 {
            return Err(broken());
        }
        let len = word(extra, 2) as usize;
        let mut data = extra.get(4..4 + len).ok_or_else(broken)?;
        if word(extra, 0) == 1 {
            for value in fields {
                if *value == u32::MAX as u64 {
                    if data.len() < 8 {
                        return Err(broken());
                    }
                    *value = qword(data, 0);
                    data = &data[8..];
                }
            }
            return Ok(());
        }
        extra = &extra[4 + len..];
    }
    Err(broken())
}

fn entry_path(name: &str) -> Result<PathBuf> {
    let clean = name.strip_suffix(['/', '\\']).unwrap_or(name);
    let mut path = PathBuf::new();
    for (depth, part) in clean.split(['/', '\\']).enumerate() {
        if depth >= 128 {
            return Err(invalid("条目目录层级过深"));
        }
        validate_filename(part).map_err(|_| invalid("条目包含不安全的路径或 Windows 设备名"))?;
        path.push(part);
    }
    Ok(path)
}

fn entries(f: &mut File, limits: ExtractLimits) -> Result<(Vec<Entry>, u64)> {
    let (offset, end, count) = directory(f)?;
    if count > limits.max_entries as u64 {
        return Err(invalid("条目数超过限制"));
    }
    f.seek(SeekFrom::Start(offset))?;
    let mut result = Vec::new();
    let mut total = 0u64;
    for _ in 0..count {
        let h = read::<46>(f)?;
        if dword(&h, 0) != 0x02014b50 || word(&h, 34) != 0 {
            return Err(broken());
        }
        let flags = word(&h, 8);
        let method = word(&h, 10);
        if flags & 0x2041 != 0 {
            return Err(invalid("不支持加密条目"));
        }
        if !matches!(method, 0 | 8) {
            return Err(invalid("仅支持存储和 Deflate 压缩算法"));
        }
        let attrs = dword(&h, 38);
        if (attrs >> 16) & 0o170000 == 0o120000 {
            return Err(invalid("禁止符号链接"));
        }
        let mut raw = vec![0; word(&h, 28) as usize];
        if raw.len() > 4096 {
            return Err(invalid("条目路径过长"));
        }
        f.read_exact(&mut raw)?;
        let name = String::from_utf8(raw).map_err(|_| invalid("文件名不是有效 UTF-8"))?;
        let path = entry_path(&name)?;
        let directory =
            name.ends_with(['/', '\\']) || attrs & 16 != 0 || (attrs >> 16) & 0o170000 == 0o040000;
        let mut extra = vec![0; word(&h, 30) as usize];
        f.read_exact(&mut extra)?;
        f.seek(SeekFrom::Current(word(&h, 32) as i64))?;
        let mut fields = [24, 20, 42].map(|i| dword(&h, i) as u64);
        if fields.contains(&(u32::MAX as u64)) {
            zip64(&extra, &mut fields)?
        }
        let [size, compressed, local] = fields;
        if directory && size != 0 || method == 0 && size != compressed || local >= offset {
            return Err(broken());
        }
        total = total
            .checked_add(size)
            .filter(|v| *v <= limits.max_total_bytes)
            .ok_or_else(|| invalid("解压总大小超过限制"))?;
        result.push(Entry {
            name,
            path,
            directory,
            flags,
            method,
            crc: dword(&h, 16),
            compressed,
            size,
            offset: local,
        });
    }
    if f.stream_position()? != end {
        return Err(broken());
    }
    let first = result
        .iter()
        .find(|e| !e.directory)
        .ok_or_else(|| invalid("压缩包中没有文件"))?;
    let root = first
        .path
        .components()
        .next()
        .ok_or_else(broken)?
        .as_os_str()
        .to_owned();
    if result
        .iter()
        .all(|e| e.path.starts_with(&root) && (e.directory || e.path.components().count() > 1))
    {
        for e in &mut result {
            e.path = e.path.components().skip(1).collect()
        }
    }
    Ok((result, offset))
}

fn copy_checked(mut input: impl Read, mut out: impl Write, e: &Entry) -> Result<()> {
    let mut left = e.size;
    let mut crc = crc32fast::Hasher::new();
    let mut buf = [0; 32768];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        left = left
            .checked_sub(n as u64)
            .ok_or_else(|| invalid("解压数据超过声明大小"))?;
        crc.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    if left != 0 || crc.finalize() != e.crc {
        return Err(invalid("长度或 CRC-32 校验不符"));
    }
    Ok(())
}

fn extract_entry(f: &mut File, e: &Entry, base: &Path, end: u64) -> Result<()> {
    f.seek(SeekFrom::Start(e.offset))?;
    let h = read::<30>(f)?;
    if dword(&h, 0) != 0x04034b50
        || word(&h, 6) != e.flags
        || word(&h, 8) != e.method
        || word(&h, 26) as usize != e.name.len()
    {
        return Err(broken());
    }
    let mut name = vec![0; e.name.len()];
    f.read_exact(&mut name)?;
    let start = f.seek(SeekFrom::Current(word(&h, 28) as i64))?;
    if name != e.name.as_bytes() || start > end || e.compressed > end - start {
        return Err(broken());
    }
    let path = base.join(&e.path);
    let mut file = if e.directory {
        fs::create_dir_all(&path)?;
        None
    } else {
        fs::create_dir_all(path.parent().ok_or_else(broken)?)?;
        Some(File::create_new(path)?)
    };
    let mut sink = std::io::sink();
    let out: &mut dyn Write = match &mut file {
        Some(f) => f,
        None => &mut sink,
    };
    let data = f.take(e.compressed);
    if e.method == 8 {
        // 让截断的流再读一个字节；正常结束的流不会消费它。
        let mut decoder = DeflateDecoder::new(data.chain(&[0u8][..]));
        copy_checked(&mut decoder, out, e)?;
        if decoder.total_in() != e.compressed {
            return Err(invalid("Deflate 数据长度不符"));
        }
    } else {
        copy_checked(data, out, e)?;
    }
    Ok(())
}

pub fn extract_zip_safely(
    archive: &Path,
    target_dir: &Path,
    limits: ExtractLimits,
) -> Result<ExtractReport> {
    let mut f = File::open(archive)?;
    let (entries, end) = entries(&mut f, limits)?;
    let parent = target_dir.parent().ok_or_else(|| invalid("目标目录无效"))?;
    fs::create_dir_all(parent)?;
    let staging = tempfile::tempdir_in(parent)?;
    let mut report = ExtractReport::default();
    for e in entries {
        extract_entry(&mut f, &e, staging.path(), end)?;
        if !e.directory {
            report.files_extracted += 1;
            report.total_bytes += e.size;
        }
    }
    fs::rename(staging.path(), target_dir)?;
    Ok(report)
}

#[cfg(test)]
pub(crate) mod tests;
