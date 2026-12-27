//! Native Windows WinHTTP HTTPS client + BCrypt SHA-256 (zero external TLS/HTTP dependencies).

use std::ffi::c_void;
use windows::core::*;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptHash, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
};

struct WinHttpHandle(*mut c_void);

impl WinHttpHandle {
    fn new(p: *mut c_void) -> Result<Self> {
        if p.is_null() {
            Err(Error::from_thread())
        } else {
            Ok(Self(p))
        }
    }
}

impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

const MAX_JSON_BYTES: usize = 4 << 20;

fn http_status_hr(code: u32) -> HRESULT {
    HRESULT(0x8019_0000u32 as i32 | code as i32)
}

/// Fetch a UTF-8 HTTPS document (e.g. GitHub Releases API JSON).
pub fn get_text(url: &str) -> Result<String> {
    fetch_bytes(url, MAX_JSON_BYTES, |_| {}).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// Fetch up to `limit` bytes over HTTPS with a live downloaded-byte progress callback.
pub fn fetch_bytes(url: &str, limit: usize, mut on_progress: impl FnMut(usize)) -> Result<Vec<u8>> {
    unsafe {
        let wide: Vec<u16> = url.encode_utf16().collect();
        let mut uc = URL_COMPONENTS {
            dwStructSize: size_of::<URL_COMPONENTS>() as u32,
            dwHostNameLength: u32::MAX,
            dwUrlPathLength: u32::MAX,
            ..Default::default()
        };
        WinHttpCrackUrl(&wide, 0, &mut uc)?;
        if uc.nScheme != WINHTTP_INTERNET_SCHEME_HTTPS {
            return Err(E_INVALIDARG.into());
        }

        let host = HSTRING::from_wide(std::slice::from_raw_parts(
            uc.lpszHostName.0,
            uc.dwHostNameLength as usize,
        ));
        let path_len = wide.as_ptr_range().end.offset_from(uc.lpszUrlPath.0) as usize;
        let path = HSTRING::from_wide(std::slice::from_raw_parts(uc.lpszUrlPath.0, path_len));

        let agent = HSTRING::from(concat!("Ease/", env!("CARGO_PKG_VERSION")));
        let session = WinHttpHandle::new(WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 5000, 8000, 8000, 15000)?;
        let conn = WinHttpHandle::new(WinHttpConnect(session.0, &host, uc.nPort, 0))?;
        let req = WinHttpHandle::new(WinHttpOpenRequest(
            conn.0,
            w!("GET"),
            &path,
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(req.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())?;

        let (mut code, mut len) = (0u32, 4u32);
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&mut code as *mut _ as _),
            &mut len,
            std::ptr::null_mut(),
        )?;
        if code != 200 {
            return Err(Error::new(http_status_hr(code), format!("HTTP {code}")));
        }

        let mut out = Vec::new();
        let mut buf = [0u8; 16384];
        loop {
            let mut read = 0u32;
            WinHttpReadData(req.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut read)?;
            if read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
            if out.len() > limit {
                return Err(Error::new(E_INVALIDARG, "Download exceeded size limit"));
            }
            on_progress(out.len());
        }
        Ok(out)
    }
}

/// Compute lowercase hex SHA-256 via Windows CNG (`BCryptHash`).
pub fn sha256_hex(data: &[u8]) -> Option<String> {
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .ok()?;
        let mut digest = [0u8; 32];
        let res = BCryptHash(alg, None, data, &mut digest).ok();
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        res.ok()?;
        let mut hex = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Some(hex)
    }
}
