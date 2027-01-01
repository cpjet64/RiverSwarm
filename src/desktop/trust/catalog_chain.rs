//! Authenticode publisher policy with a process-local private CA trust engine.
//! WinTrust verifies the signed bytes and RFC 3161 countersignature. The TSA
//! chain uses Windows system anchors; only the publisher uses our private root.
use std::{ffi::CStr, mem::size_of, ptr, slice};

use windows_sys::Win32::{
    Foundation::TRUST_E_SUBJECT_NOT_TRUSTED,
    Security::{Cryptography::*, WinTrust::*},
};

const ROOT: &[u8] = include_bytes!("../../../ci/signing/certs/root.der");
const ISSUER: &[u8] = include_bytes!("../../../ci/signing/certs/intermediate.der");
const PUBLISHER: &[u8] = include_bytes!("../../../ci/signing/certs/publisher.der");
const OFFLINE: u32 = CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL
    | CERT_CHAIN_DISABLE_AIA
    | CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE
    | CERT_CHAIN_DISABLE_MY_PEER_TRUST;

struct MemoryStore(HCERTSTORE);

impl MemoryStore {
    fn new(cert: &[u8]) -> Result<Self, String> {
        let handle = unsafe { CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, ptr::null()) };
        if handle.is_null() {
            return Err("Windows could not open a private certificate store.".into());
        }
        let store = Self(handle);
        if unsafe {
            CertAddEncodedCertificateToStore(
                store.0,
                X509_ASN_ENCODING,
                cert.as_ptr(),
                cert.len() as u32,
                CERT_STORE_ADD_NEW,
                ptr::null_mut(),
            )
        } == 0
        {
            return Err("Windows rejected the pinned publisher certificate chain.".into());
        }
        Ok(store)
    }
}

impl Drop for MemoryStore {
    fn drop(&mut self) {
        unsafe { CertCloseStore(self.0, 0) };
    }
}

struct Engine(HCERTCHAINENGINE);

impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { CertFreeCertificateChainEngine(self.0) };
    }
}

fn exclusive_engine(root: &MemoryStore, intermediate: &MemoryStore) -> Result<Engine, String> {
    let mut additional = intermediate.0;
    let config = CERT_CHAIN_ENGINE_CONFIG {
        cbSize: size_of::<CERT_CHAIN_ENGINE_CONFIG>() as u32,
        hExclusiveRoot: root.0,
        cAdditionalStore: 1,
        rghAdditionalStore: &mut additional,
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    if unsafe { CertCreateCertificateChainEngine(&config, &mut handle) } == 0 {
        return Err("Windows could not create an isolated publisher trust engine.".into());
    }
    Ok(Engine(handle))
}

fn requested_usage(oid: &mut *mut u8) -> CERT_CHAIN_PARA {
    CERT_CHAIN_PARA {
        cbSize: size_of::<CERT_CHAIN_PARA>() as u32,
        RequestedUsage: CERT_USAGE_MATCH {
            dwType: USAGE_MATCH_TYPE_AND,
            Usage: CTL_USAGE {
                cUsageIdentifier: 1,
                rgpszUsageIdentifier: oid,
            },
        },
        ..Default::default()
    }
}

fn chain_info(
    engine: HCERTCHAINENGINE,
    params: &mut CERT_CHAIN_PARA,
) -> WTD_GENERIC_CHAIN_POLICY_CREATE_INFO {
    WTD_GENERIC_CHAIN_POLICY_CREATE_INFO {
        Anonymous: WTD_GENERIC_CHAIN_POLICY_CREATE_INFO_0 {
            cbStruct: size_of::<WTD_GENERIC_CHAIN_POLICY_CREATE_INFO>() as u32,
        },
        hChainEngine: engine,
        pChainPara: params,
        dwFlags: OFFLINE,
        ..Default::default()
    }
}

pub(super) fn verify_authenticode(path: &[u16]) -> Result<(), String> {
    let root = MemoryStore::new(ROOT)?;
    let issuer = MemoryStore::new(ISSUER)?;
    let engine = exclusive_engine(&root, &issuer)?;
    let mut sign_oid = szOID_PKIX_KP_CODE_SIGNING.cast_mut();
    let mut time_oid = szOID_PKIX_KP_TIMESTAMP_SIGNING.cast_mut();
    let mut publisher_usage = requested_usage(&mut sign_oid);
    let mut time_usage = requested_usage(&mut time_oid);
    let mut signer = chain_info(engine.0, &mut publisher_usage);
    let mut tsa = chain_info(ptr::null_mut(), &mut time_usage);
    let mut checked = false;
    let mut policy = WTD_GENERIC_CHAIN_POLICY_DATA {
        Anonymous: WTD_GENERIC_CHAIN_POLICY_DATA_0 {
            cbStruct: size_of::<WTD_GENERIC_CHAIN_POLICY_DATA>() as u32,
        },
        pSignerChainInfo: &mut signer,
        pCounterSignerChainInfo: &mut tsa,
        pfnPolicyCallback: Some(publisher_policy),
        pvPolicyArg: ptr::from_mut(&mut checked).cast(),
    };
    let mut file = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        pPolicyCallbackData: ptr::from_mut(&mut policy).cast(),
        dwUIChoice: WTD_UI_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut file },
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_DISABLE_MD2_MD4 | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_CHAIN_VERIFY;
    let result =
        unsafe { WinVerifyTrust(-1isize as _, &mut action, ptr::from_mut(&mut trust).cast()) };
    if result != 0 || !checked {
        return Err(format!(
            "The signed package failed publisher verification (0x{result:08X})."
        ));
    }
    Ok(())
}

unsafe extern "system" fn publisher_policy(
    provider: *mut CRYPT_PROVIDER_DATA,
    _step: u32,
    _registry: u32,
    count: u32,
    signers: *mut *mut WTD_GENERIC_CHAIN_POLICY_SIGNER_INFO,
    checked: *mut std::ffi::c_void,
) -> i32 {
    let Some(provider) = (unsafe { provider.as_ref() }) else {
        return TRUST_E_SUBJECT_NOT_TRUSTED;
    };
    if count != 1
        || signers.is_null()
        || checked.is_null()
        || provider.dwError != 0
        || provider.padwTrustStepErrors.is_null()
        || !(1..=128).contains(&provider.cdwTrustStepErrors)
    {
        return TRUST_E_SUBJECT_NOT_TRUSTED;
    }
    let errors = unsafe {
        slice::from_raw_parts(
            provider.padwTrustStepErrors,
            provider.cdwTrustStepErrors as usize,
        )
    };
    if let Some(&error) = errors.iter().find(|&&error| error != 0) {
        return error as i32;
    }
    let Some(signer) = (unsafe { (*signers).as_ref() }) else {
        return TRUST_E_SUBJECT_NOT_TRUSTED;
    };
    if !valid_signer(signer) {
        return TRUST_E_SUBJECT_NOT_TRUSTED;
    }
    unsafe {
        *checked.cast::<bool>() = true;
    }
    0
}

fn valid_signer(signer: &WTD_GENERIC_CHAIN_POLICY_SIGNER_INFO) -> bool {
    let Some(info) = (unsafe { signer.pMsgSignerInfo.as_ref() }) else {
        return false;
    };
    if info.HashAlgorithm.pszObjId.is_null()
        || unsafe { CStr::from_ptr(info.HashAlgorithm.pszObjId.cast()) }
            != c"2.16.840.1.101.3.4.2.1"
        || !has_rfc3161_timestamp(&info.UnauthAttrs)
        || signer.dwError != 0
        || signer.cCounterSigner != 1
        || signer.rgpCounterSigner.is_null()
        || !pinned_chain(signer.pChainContext)
    {
        return false;
    }
    let Some(tsa) = (unsafe { (*signer.rgpCounterSigner).as_ref() }) else {
        return false;
    };
    let mut extra = AUTHENTICODE_EXTRA_CERT_CHAIN_POLICY_PARA {
        cbSize: size_of::<AUTHENTICODE_EXTRA_CERT_CHAIN_POLICY_PARA>() as u32,
        pSignerInfo: signer.pMsgSignerInfo,
        ..Default::default()
    };
    policy_satisfied(
        signer,
        CERT_CHAIN_POLICY_AUTHENTICODE,
        ptr::from_mut(&mut extra).cast(),
    ) && policy_satisfied(tsa, CERT_CHAIN_POLICY_AUTHENTICODE_TS, ptr::null_mut())
}

fn has_rfc3161_timestamp(attrs: &CRYPT_ATTRIBUTES) -> bool {
    if attrs.cAttr != 1 {
        return false;
    }
    let Some(attr) = (unsafe { attrs.rgAttr.as_ref() }) else {
        return false;
    };
    // Match the signed message selected by WinTrust, then independently require
    // its verified countersigner and timestamp chain in valid_signer().
    attr.cValue == 1
        && !attr.rgValue.is_null()
        && !attr.pszObjId.is_null()
        && unsafe { CStr::from_ptr(attr.pszObjId.cast()) } == c"1.3.6.1.4.1.311.3.3.1"
}

fn policy_satisfied(
    signer: &WTD_GENERIC_CHAIN_POLICY_SIGNER_INFO,
    policy: *const u8,
    extra: *mut std::ffi::c_void,
) -> bool {
    let Some(chain) = (unsafe { signer.pChainContext.as_ref() }) else {
        return false;
    };
    if signer.dwError != 0 || chain.TrustStatus.dwErrorStatus != 0 {
        return false;
    }
    let params = CERT_CHAIN_POLICY_PARA {
        cbSize: size_of::<CERT_CHAIN_POLICY_PARA>() as u32,
        pvExtraPolicyPara: extra,
        ..Default::default()
    };
    let mut status = CERT_CHAIN_POLICY_STATUS {
        cbSize: size_of::<CERT_CHAIN_POLICY_STATUS>() as u32,
        ..Default::default()
    };
    unsafe {
        CertVerifyCertificateChainPolicy(policy, chain, &params, &mut status) != 0
            && status.dwError == 0
    }
}

fn pinned_chain(chain: *const CERT_CHAIN_CONTEXT) -> bool {
    let Some(chain) = (unsafe { chain.as_ref() }) else {
        return false;
    };
    if chain.cChain != 1 || chain.rgpChain.is_null() {
        return false;
    }
    let Some(simple) = (unsafe { (*chain.rgpChain).as_ref() }) else {
        return false;
    };
    if simple.cElement != 3 || simple.rgpElement.is_null() {
        return false;
    }
    let elements = unsafe { slice::from_raw_parts(simple.rgpElement, 3) };
    elements
        .iter()
        .zip([PUBLISHER, ISSUER, ROOT])
        .all(|(&element, der)| {
            let cert = unsafe { element.as_ref().and_then(|e| e.pCertContext.as_ref()) };
            cert.is_some_and(|cert| {
                cert.cbCertEncoded as usize == der.len()
                    && !cert.pbCertEncoded.is_null()
                    && unsafe { slice::from_raw_parts(cert.pbCertEncoded, der.len()) } == der
            })
        })
}

#[cfg(test)]
mod timestamp_tests {
    use super::*;

    #[test]
    fn timestamp_binding_must_be_a_single_rfc3161_attribute() {
        let mut value = CRYPT_INTEGER_BLOB::default();
        let mut attr = CRYPT_ATTRIBUTE {
            pszObjId: szOID_RFC3161_counterSign.cast_mut(),
            cValue: 1,
            rgValue: &mut value,
        };
        let attrs = CRYPT_ATTRIBUTES {
            cAttr: 1,
            rgAttr: &mut attr,
        };
        assert!(has_rfc3161_timestamp(&attrs));
        let mut legacy = CRYPT_ATTRIBUTE {
            pszObjId: szOID_RSA_counterSign.cast_mut(),
            ..attr
        };
        assert!(!has_rfc3161_timestamp(&CRYPT_ATTRIBUTES {
            cAttr: 1,
            rgAttr: &mut legacy
        }));
        assert!(!has_rfc3161_timestamp(&CRYPT_ATTRIBUTES::default()));
    }
}
