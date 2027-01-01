"""Return the signer of a file whose embedded signature passes the Windows trust provider."""

import ctypes as ct
from ctypes import wintypes as wt
import hashlib
import uuid


PUBLISHER = "0f5b7d34abd1a624690b2b6744b0c8b0ffcf8023337c4e321556cbc44701b838"
WINTRUST = ct.WinDLL("wintrust")
GUID = ct.c_ubyte * 16
AUTHENTICODE = GUID.from_buffer_copy(uuid.UUID("00aac56b-cd44-11d0-8cc2-00c04fc295ee").bytes_le)


class FileInfo(ct.Structure):
    _fields_ = [("size", wt.DWORD), ("path", wt.LPCWSTR), ("handle", wt.HANDLE),
                ("known_subject", ct.c_void_p)]


class TrustData(ct.Structure):
    _fields_ = [
        ("size", wt.DWORD), ("policy_data", ct.c_void_p), ("client_data", ct.c_void_p),
        ("ui", wt.DWORD), ("revocation", wt.DWORD), ("choice", wt.DWORD),
        ("file", ct.POINTER(FileInfo)), ("action", wt.DWORD), ("state", wt.HANDLE),
        ("url", wt.LPWSTR), ("flags", wt.DWORD), ("ui_context", wt.DWORD),
        ("signature_settings", ct.c_void_p),
    ]


class Certificate(ct.Structure):
    # Access only the leading fields of Windows' CERT_CONTEXT.
    _fields_ = [("encoding", wt.DWORD), ("encoded", ct.c_void_p), ("length", wt.DWORD)]


class ProviderCertificate(ct.Structure):
    _fields_ = [("size", wt.DWORD), ("cert", ct.POINTER(Certificate))]


def api(name, returns, *types):
    function = getattr(WINTRUST, name)
    function.restype = returns
    function.argtypes = types
    return function


verify = api("WinVerifyTrust", wt.LONG, wt.HWND, ct.POINTER(GUID), ct.POINTER(TrustData))
data_from_state = api("WTHelperProvDataFromStateData", ct.c_void_p, wt.HANDLE)
get_signer = api("WTHelperGetProvSignerFromChain", ct.c_void_p, ct.c_void_p, wt.DWORD, wt.BOOL, wt.DWORD)
get_cert = api("WTHelperGetProvCertFromChain", ct.POINTER(ProviderCertificate), ct.c_void_p, wt.DWORD)


def signer_hash(path):
    info = FileInfo(ct.sizeof(FileInfo), str(path), None, None)
    trust = TrustData()
    trust.size = ct.sizeof(TrustData)
    trust.ui = 2  # WTD_UI_NONE
    trust.choice = 1  # WTD_CHOICE_FILE
    trust.file = ct.pointer(info)
    trust.action = 1  # WTD_STATEACTION_VERIFY
    try:
        result = verify(-1, ct.byref(AUTHENTICODE), ct.byref(trust))
        if result != 0:
            raise ValueError(f"Windows trust rejected {path.name}: 0x{result & 0xFFFFFFFF:08X}")
        data = data_from_state(trust.state)
        signer = get_signer(data, 0, False, 0) if data else None
        cert = get_cert(signer, 0) if signer else None
        if not cert or not cert.contents.cert:
            raise ValueError(f"No verified publisher certificate on {path.name}")
        leaf = cert.contents.cert.contents
        if not leaf.encoded or not 0 < leaf.length < 1024 * 1024:
            raise ValueError("Invalid Windows certificate context")
        return hashlib.sha256(ct.string_at(leaf.encoded, leaf.length)).hexdigest()
    finally:
        if trust.state:
            trust.action = 2  # WTD_STATEACTION_CLOSE
            verify(-1, ct.byref(AUTHENTICODE), ct.byref(trust))


def check_publisher(path):
    if signer_hash(path) != PUBLISHER:
        raise ValueError(f"Unexpected release publisher on {path.name}")
