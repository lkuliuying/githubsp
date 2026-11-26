use crate::error::{DownloadError, ErrorKind, Result};
use serde::Serialize;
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
    let len = token.len();
    if len <= 8 {
        return "****".into();
    }
    format!("{}…{}", &token[..4], &token[len - 4..])
}

fn target_name(data_dir: &Path) -> String {
    let canonical = dunce::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_owned());
    let text = canonical
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    let digest = format!("{:x}", Sha256::digest(text.as_bytes()));
    format!("GitHubSP:github_pat:{}", &digest[..16])
}

#[cfg(windows)]
pub fn get_token(data_dir: &Path) -> Result<Option<String>> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Credentials::{
        CredFree, CredReadW, CREDENTIALW, CRED_TYPE_GENERIC,
    };
    let target: Vec<u16> = target_name(data_dir)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let mut ptr: *mut CREDENTIALW = null_mut();
    let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) };
    if ok == 0 {
        let code = std::io::Error::last_os_error().raw_os_error();
        // ERROR_NOT_FOUND = 1168
        if code == Some(1168) {
            return Ok(None);
        }
        return Err(DownloadError::new(
            ErrorKind::Permission,
            "无法读取系统凭据库中的 GitHub Token",
        ));
    }
    let token = unsafe {
        let cred = &*ptr;
        let result = if cred.CredentialBlob.is_null() || cred.CredentialBlobSize == 0 {
            None
        } else {
            let bytes =
                std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
            String::from_utf8(bytes.to_vec())
                .ok()
                .filter(|s| !s.is_empty())
        };
        CredFree(ptr.cast());
        result
    };
    Ok(token)
}

#[cfg(windows)]
pub fn set_token(data_dir: &Path, token: Option<&str>) -> Result<TokenStatus> {
    let Some(raw) = token.map(str::trim).filter(|s| !s.is_empty()) else {
        clear_token(data_dir)?;
        return Ok(TokenStatus::default());
    };
    let cleaned = validate_token(raw)?;
    let target: Vec<u16> = target_name(data_dir)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let user: Vec<u16> = "githubsp".encode_utf16().chain(Some(0)).collect();
    let mut blob = cleaned.as_bytes().to_vec();
    let blob_len = u32::try_from(blob.len())
        .map_err(|_| DownloadError::new(ErrorKind::InvalidInput, "GitHub Token 过长"))?;
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::Credentials::{
        CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };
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
    if ok == 0 {
        return Err(DownloadError::new(
            ErrorKind::Permission,
            format!(
                "无法保存 GitHub Token 到系统凭据库：{}",
                std::io::Error::last_os_error()
            ),
        ));
    }
    Ok(TokenStatus {
        configured: true,
        hint: Some(mask_token(&cleaned)),
    })
}

#[cfg(windows)]
pub fn clear_token(data_dir: &Path) -> Result<()> {
    use windows_sys::Win32::Security::Credentials::{CredDeleteW, CRED_TYPE_GENERIC};
    let target: Vec<u16> = target_name(data_dir)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
    if ok == 0 {
        let code = std::io::Error::last_os_error().raw_os_error();
        if code != Some(1168) {
            return Err(DownloadError::new(
                ErrorKind::Permission,
                format!(
                    "无法清除系统凭据库中的 GitHub Token：{}",
                    std::io::Error::last_os_error()
                ),
            ));
        }
    }
    Ok(())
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
}
