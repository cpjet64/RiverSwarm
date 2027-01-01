import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from catalog_evidence import MICROSOFT_CTL, SIGNED_DATA, certificate_bag


def tlv(tag, content):
    return bytes([tag, len(content)]) + content


def fixture(certificates, content_oid=MICROSOFT_CTL):
    fields = tlv(2, b"\x01") + tlv(0x31, b"") + tlv(0x30, tlv(6, content_oid))
    signed = fields + tlv(0xA0, b"".join(certificates)) + tlv(0x31, b"")
    return tlv(0x30, tlv(6, SIGNED_DATA) + tlv(0xA0, tlv(0x30, signed)))


@unittest.skipUnless(sys.platform == "win32", "Windows signing diagnostics")
class CatalogEvidenceTests(unittest.TestCase):
    def test_reports_original_order(self):
        certificates = [tlv(0x30, b"b"), tlv(0x30, b"a")]
        self.assertEqual(certificate_bag(fixture(certificates)), certificates)
        self.assertEqual(certificate_bag(fixture(certificates[::-1])), certificates[::-1])

    def test_rejects_wrong_types_truncation_and_trailing_data(self):
        certificates = [tlv(0x30, b"x")]
        catalog = fixture(certificates)
        for invalid in (catalog[:-1], catalog + b"\0", fixture(certificates, SIGNED_DATA),
                        fixture([]), fixture([tlv(2, b"\1")])):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                certificate_bag(invalid)


if __name__ == "__main__":
    unittest.main()
