use crate::error::{DownloadError, ErrorKind, Result};
use serde::Serialize;
#[cfg(windows)]
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenStatus {
    pub configured: bool,
    pub hint: Option<String>,
}

pub fn validate_token(token: &str) -> Result<String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err(DownloadError::new(
            ErrorKind::InvalidInput,
            "GitHub Token 不能为空",
        ));
    }
    if trimmed.len() > 512
        || trimmed
            .bytes()
            .any(|b| !b.is_ascii() || b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(DownloadError::new(
            ErrorKind::InvalidInput,
            "GitHub Token 格式无效，请仅粘贴 Token 本身（不含空格或换行）",
        ));
    }
    Ok(trimmed.to_owned())
}

pub fn mask_token(token: &str) -> String {
    let mut chars = token.char_indices();
    match (chars.nth(4), chars.nth_back(3)) {
        (Some((prefix_end, _)), Some((suffix_start, _))) => {
            format!("{}…{}", &token[..prefix_end], &token[suffix_start..])
        }
        _ => "****".into(),
    }
}

#[cfg(windows)]
fn target_name(data_dir: &Path) -> String {
    let canonical = dunce::canonicalize(data_dir)
        .or_else(|_| std::path::absolute(data_dir))
        .unwrap_or_else(|_| data_dir.to_owned());
    let text = canonical
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    format!("GitHubSP:github_pat:{}", &digest[..16])
}

#[cfg(windows)]
pub fn get_token(data_dir: &Path) -> Result<Option<String>> {
    vault::read(&target_name(data_dir))?
        .as_deref()
        .map(validate_token)
        .transpose()
}

#[cfg(windows)]
pub fn set_token(data_dir: &Path, token: Option<&str>) -> Result<TokenStatus> {
    let Some(raw) = token.map(str::trim).filter(|s| !s.is_empty()) else {
        clear_token(data_dir)?;
        return Ok(TokenStatus::default());
    };
    let cleaned = validate_token(raw)?;
    vault::write(&target_name(data_dir), &cleaned)?;
    Ok(TokenStatus {
        configured: true,
        hint: Some(mask_token(&cleaned)),
    })
}

#[cfg(windows)]
pub fn clear_token(data_dir: &Path) -> Result<()> {
    vault::delete(&target_name(data_dir))
}

/// Windows 凭据管理器的读写。
#[cfg(all(windows, not(test)))]
mod vault {
    use crate::error::{DownloadError, ErrorKind, Result};
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    // ERROR_NOT_FOUND
    const NOT_FOUND: i32 = 1168;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    pub fn read(name: &str) -> Result<Option<String>> {
        let target = wide(name);
        let mut ptr: *mut CREDENTIALW = null_mut();
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(NOT_FOUND) {
                return Ok(None);
            }
            return Err(DownloadError::new(
                ErrorKind::Permission,
                format!("无法读取系统凭据库中的 GitHub Token：{error}"),
            ));
        }
        let token = unsafe {
            let cred = &*ptr;
            let result = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
                None
            } else {
                let bytes = std::slice::from_raw_parts(
                    cred.CredentialBlob,
                    cred.CredentialBlobSize as usize,
                );
                String::from_utf8(bytes.to_vec())
                    .ok()
                    .filter(|s| !s.is_empty())
            };
            CredFree(ptr.cast());
            result
        };
        token.map(Some).ok_or_else(|| {
            DownloadError::new(
                ErrorKind::InvalidInput,
                "系统凭据库中的 GitHub Token 已损坏，请重新设置",
            )
        })
    }

    pub fn write(name: &str, token: &str) -> Result<()> {
        let target = wide(name);
        let user = wide("githubsp");
        let mut blob = token.as_bytes().to_vec();
        let blob_len = u32::try_from(blob.len())
            .map_err(|_| DownloadError::new(ErrorKind::InvalidInput, "GitHub Token 过长"))?;
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_ptr() as *mut u16,
            Comment: null_mut(),
            LastWritten: windows_sys::Win32::Foundation::FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob_len,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: null_mut(),
            TargetAlias: null_mut(),
            UserName: user.as_ptr() as *mut u16,
        };
        let ok = unsafe { CredWriteW(&cred, 0) };
        for byte in &mut blob {
            unsafe { std::ptr::write_volatile(byte, 0) }
        }
        if ok == 0 {
            return Err(DownloadError::new(
                ErrorKind::Permission,
                format!(
                    "无法保存 GitHub Token 到系统凭据库：{}",
                    std::io::Error::last_os_error()
                ),
            ));
        }
        Ok(())
    }

    pub fn delete(name: &str) -> Result<()> {
        let target = wide(name);
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() != Some(NOT_FOUND) {
                return Err(DownloadError::new(
                    ErrorKind::Permission,
                    format!("无法清除系统凭据库中的 GitHub Token：{error}"),
                ));
            }
        }
        Ok(())
    }
}

/// 单元测试不碰用户真实的系统凭据库（并行测试时它的写入/删除也不能立刻稳定读到），改用进程内存。
#[cfg(all(windows, test))]
mod vault {
    use crate::error::Result;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    fn entries() -> std::sync::MutexGuard<'static, HashMap<String, String>> {
        static ENTRIES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        ENTRIES
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn read(name: &str) -> Result<Option<String>> {
        Ok(entries().get(name).cloned())
    }

    pub fn write(name: &str, token: &str) -> Result<()> {
        entries().insert(name.to_owned(), token.to_owned());
        Ok(())
    }

    pub fn delete(name: &str) -> Result<()> {
        entries().remove(name);
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn get_token(_data_dir: &Path) -> Result<Option<String>> {
    Ok(None)
}

#[cfg(not(windows))]
pub fn set_token(_data_dir: &Path, _token: Option<&str>) -> Result<TokenStatus> {
    Err(DownloadError::new(
        ErrorKind::Permission,
        "当前平台不支持系统凭据库保存 GitHub Token",
    ))
}

#[cfg(not(windows))]
pub fn clear_token(_data_dir: &Path) -> Result<()> {
    Ok(())
}

pub fn token_status(data_dir: &Path) -> Result<TokenStatus> {
    match get_token(data_dir)? {
        Some(token) => Ok(TokenStatus {
            configured: true,
            hint: Some(mask_token(&token)),
        }),
        None => Ok(TokenStatus::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn corrupt_saved_token_and_path_alias() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new");
        let name = target_name(&path);
        assert_eq!(name, target_name(&path.join("")));
        vault::write(&name, "g\0h\0").unwrap();
        assert!(get_token(&path).is_err());
        vault::delete(&name).unwrap();
    }
    #[test]
    fn validates_and_masks_tokens() {
        assert_eq!(
            validate_token("  ghp_1234567890abcdef  ").unwrap(),
            "ghp_1234567890abcdef"
        );
        assert_eq!(mask_token("ghp_1234567890abcdef"), "ghp_…cdef");
        assert_eq!(mask_token("short"), "****");
        assert!(validate_token("   ").is_err());
        assert!(validate_token("ghp_bad token").is_err());
        assert!(validate_token("ghp_bad\ntoken").is_err());
    }

    #[test]
    fn masks_unicode_tokens_by_character() {
        assert_eq!(mask_token("甲乙丙丁戊己庚辛"), "****");
        assert_eq!(mask_token("甲乙丙丁戊己庚辛壬"), "甲乙丙丁…己庚辛壬");
        assert_eq!(mask_token("🔑abc_hidden_def🦀"), "🔑abc…def🦀");
    }
}
