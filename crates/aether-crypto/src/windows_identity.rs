//! Desktop-only identity. Use from a WinRT-initialized foreground UI thread
//! in the interactive user's session. Never prompt from the Windows service.
use crate::{
    Error, Result,
    approval::{Challenge, Purpose},
};
use p256::ecdsa::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};
use std::ptr;
use windows::{
    Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier},
    Win32::{
        Foundation::HWND,
        System::WinRT::IUserConsentVerifierInterop,
        UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    },
    core::{HSTRING, factory},
};
use windows_future::IAsyncOperation;
use windows_sys::{
    Win32::{Foundation::NTE_BAD_KEYSET, Security::Cryptography::*},
    core::PCWSTR,
};

const KEY_NAME: PCWSTR = windows_sys::core::w!("AetherDeck.UserApproval.P256.v1");

/// Handles are intentionally private. No arbitrary-message signing interface.
struct Handle(NCRYPT_HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: A unique open provider or key returned by NCrypt. No aliases escape.
        unsafe {
            NCryptFreeObject(self.0);
        }
    }
}

fn success(status: i32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Auth)
    }
}

fn property(handle: &Handle, property: PCWSTR) -> Result<u32> {
    let mut value = [0; 4];
    let mut len = 0;
    // SAFETY: All call sites pass static NUL-terminated CNG property names.
    // The handle stays open and both outputs are valid for the supplied sizes.
    success(unsafe { NCryptGetProperty(handle.0, property, value.as_mut_ptr(), 4, &mut len, 0) })?;
    if len != 4 {
        return Err(Error::Auth);
    }
    Ok(u32::from_le_bytes(value))
}

/// TPM-backed CNG signing key. No automatic software fallback or overwrite.
pub struct PlatformIdentity {
    key: Handle,
    // Keep provider alive until after the key handle has closed.
    _provider: Handle,
    public: [u8; 65],
}

impl PlatformIdentity {
    /// Load only. A missing or invalid identity requires explicit enrollment.
    pub fn open() -> Result<Self> {
        Self::load(false)
    }

    /// Provision only when no such key exists, with no overwrite flags.
    pub fn enroll() -> Result<Self> {
        Self::load(true)
    }

    fn load(create: bool) -> Result<Self> {
        let mut handle = 0;
        // SAFETY: The provider name is a static wide string and the output is writable.
        success(unsafe { NCryptOpenStorageProvider(&mut handle, MS_PLATFORM_CRYPTO_PROVIDER, 0) })?;
        let provider = Handle(handle);
        let implementation = property(&provider, NCRYPT_IMPL_TYPE_PROPERTY)?;
        if implementation & NCRYPT_IMPL_HARDWARE_FLAG == 0
            || implementation & NCRYPT_IMPL_SOFTWARE_FLAG != 0
        {
            return Err(Error::Auth);
        }
        let mut raw = 0;
        // SAFETY: Live provider, fixed wide key name, writable handle output.
        let status =
            unsafe { NCryptOpenKey(provider.0, &mut raw, KEY_NAME, 0, NCRYPT_SILENT_FLAG) };
        let key = if create && status == NTE_BAD_KEYSET {
            // SAFETY: The algorithm and name are NUL-terminated, with per-user scope.
            success(unsafe {
                NCryptCreatePersistedKey(
                    provider.0,
                    &mut raw,
                    NCRYPT_ECDSA_P256_ALGORITHM,
                    KEY_NAME,
                    0,
                    0,
                )
            })?;
            let key = Handle(raw);
            let usage = NCRYPT_ALLOW_SIGNING_FLAG.to_le_bytes();
            // SAFETY: Valid key under construction, four-byte usage property.
            success(unsafe {
                NCryptSetProperty(key.0, NCRYPT_KEY_USAGE_PROPERTY, usage.as_ptr(), 4, 0)
            })?;
            // SAFETY: This key is newly created and not finalized yet.
            success(unsafe { NCryptFinalizeKey(key.0, NCRYPT_SILENT_FLAG) })?;
            key
        } else {
            success(status)?;
            Handle(raw)
        };
        if property(&key, NCRYPT_EXPORT_POLICY_PROPERTY)? != 0
            || property(&key, NCRYPT_KEY_USAGE_PROPERTY)? != NCRYPT_ALLOW_SIGNING_FLAG
        {
            return Err(Error::Auth);
        }
        // Require the TPM 2.0 key-name property as well as hardware-backed ECC.
        let mut name_len = 0;
        // SAFETY: A null buffer and size zero query the required length.
        success(unsafe {
            NCryptGetProperty(
                key.0,
                NCRYPT_PCP_TPM2BNAME_PROPERTY,
                ptr::null_mut(),
                0,
                &mut name_len,
                0,
            )
        })?;
        if name_len < 34 {
            return Err(Error::Auth);
        }
        let mut blob = [0; 72];
        let mut len = 0;
        // SAFETY: Public ECC blob only. Two u32 header fields plus two
        // 32-byte coordinates fit exactly. Larger blobs fail without truncation.
        success(unsafe {
            NCryptExportKey(
                key.0,
                0,
                BCRYPT_ECCPUBLIC_BLOB,
                ptr::null(),
                blob.as_mut_ptr(),
                72,
                &mut len,
                NCRYPT_SILENT_FLAG,
            )
        })?;
        if len != 72
            || blob[..4] != BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes()
            || blob[4..8] != 32_u32.to_le_bytes()
        {
            return Err(Error::Auth);
        }
        let mut public = [4; 65];
        public[1..].copy_from_slice(&blob[8..]);
        VerifyingKey::from_sec1_bytes(&public).map_err(|_| Error::Auth)?;
        Ok(Self {
            key,
            _provider: provider,
            public,
        })
    }

    pub fn public_key(&self) -> &[u8; 65] {
        &self.public
    }

    /// PlatformIdentity accepts only an Authority-created challenge. The
    /// calling window must be foreground and owned by this process.
    pub async fn sign_with_hello(&self, window: HWND, challenge: &Challenge) -> Result<Vec<u8>> {
        if challenge.remaining().is_zero() {
            return Err(Error::Expired);
        }
        if challenge.signing_payload()[53..85] != Sha256::digest(self.public)[..] {
            return Err(Error::Auth);
        }
        let mut pid = 0;
        // SAFETY: Win32 validates the HWND. pid is writable throughout the call.
        let owner = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
        // SAFETY: GetForegroundWindow has no parameters or ownership transfer.
        if owner == 0 || pid != std::process::id() || unsafe { GetForegroundWindow() } != window {
            return Err(Error::Auth);
        }
        let action = match challenge.purpose() {
            Purpose::StartPrivate => "Start private streaming",
            Purpose::UnlockHost => "Unlock the AetherDeck host",
            Purpose::ApproveSpectator => "Approve a read-only viewer",
        };
        let message = HSTRING::from(format!(
            "AetherDeck • {action} • {:016X}",
            challenge.subject_id()
        ));
        let verifier = factory::<UserConsentVerifier, IUserConsentVerifierInterop>()
            .map_err(|_| Error::Auth)?;
        // SAFETY: Foreground window belongs to us. WinRT receives a live HSTRING
        // and returns the documented async operation interface via its IID.
        let approval: IAsyncOperation<UserConsentVerificationResult> =
            unsafe { verifier.RequestVerificationForWindowAsync(window, &message) }
                .map_err(|_| Error::Auth)?;
        if approval.await.map_err(|_| Error::Auth)? != UserConsentVerificationResult::Verified {
            return Err(Error::Auth);
        }
        if challenge.remaining().is_zero() {
            return Err(Error::Expired);
        }
        let hash = Sha256::digest(challenge.signing_payload());
        let mut signature = [0; 64];
        let mut written = 0;
        // SAFETY: Open P-256 key, SHA-256 digest of 32 bytes, 64-byte raw
        // signature destination. ECDSA has no padding parameter.
        success(unsafe {
            NCryptSignHash(
                self.key.0,
                ptr::null(),
                hash.as_ptr(),
                32,
                signature.as_mut_ptr(),
                64,
                &mut written,
                NCRYPT_SILENT_FLAG,
            )
        })?;
        if written != 64 {
            return Err(Error::Auth);
        }
        let sig = Signature::from_slice(&signature).map_err(|_| Error::Auth)?;
        Ok(sig.to_der().as_bytes().to_vec())
    }
}
