//! Encryption for the current Windows user (DPAPI). Other users of this PC, and
//! this user on another PC, cannot decrypt the result.

use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        // Longer data is cut off here, and then does not decrypt.
        cbData: u32::try_from(data.len()).unwrap_or(u32::MAX),
        pbData: data.as_ptr().cast_mut(),
    }
}

/// Copies what Windows allocated, and frees it.
fn take(output: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if output.pbData.is_null() {
        return Vec::new();
    }
    // SAFETY: Windows filled in both fields. The memory is overwritten, since
    // it can hold the secret, and not used after it is freed.
    unsafe {
        let memory = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let copy = memory.to_vec();
        memory.fill(0);
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        copy
    }
}

/// Encrypts the data. Works without asking the user anything.
pub fn encrypt(data: &[u8]) -> windows::core::Result<Vec<u8>> {
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input outlives the call, which does not change it.
    unsafe {
        CryptProtectData(
            &blob(data),
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    Ok(take(output))
}

/// Decrypts what [`encrypt`] made. Fails if it is damaged or from another user.
pub fn decrypt(data: &[u8]) -> windows::core::Result<Vec<u8>> {
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: the input outlives the call, which does not change it.
    unsafe {
        CryptUnprotectData(
            &blob(data),
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    Ok(take(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_encrypted_form_hides_the_text() {
        let text = b"0123456789abcdef";
        let encrypted = encrypt(text).unwrap();
        assert!(!encrypted.windows(text.len()).any(|part| part == text));
        assert_eq!(decrypt(&encrypted).unwrap(), text);
        assert_eq!(decrypt(&encrypt(b"").unwrap()).unwrap(), b"");

        let mut damaged = encrypted;
        *damaged.last_mut().unwrap() ^= 1;
        assert!(decrypt(&damaged).is_err());
        assert!(decrypt(text).is_err());
    }
}
