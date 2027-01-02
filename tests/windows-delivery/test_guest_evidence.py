"""Windows-only receipt tests. No hypervisor, signing service or network."""

from copy import deepcopy
import os
import unittest

import guest_evidence as evidence

CLI = "f" * 64
QEMU = "a" * 64


def record(index):
    return {
        "phase": ("install", "mutate", "verify", "verify")[index],
        "boot_id": f"12345678-aaaa-4123-8abc-{index:012x}",
        "first_sha256": "1" * 64,
        "second_sha256": "-" if index == 0 else "2" * 64,
        "accelerator": "tcg",
        "shutdown": "guest-shutdown",
        "disk_only": index > 0,
        "cli_pid": 100 + index,
        "elapsed_ms": 3000,
    }


def receipt():
    return {
        "schema": "riverswarm.windows.alpine.v1",
        "id": "e" * 32,
        "name": "rsboot-123456789abc",
        "accel": "software",
        "status": "passed",
        "stage": "complete",
        "deleted": True,
        "started_utc": "2027-01-01T01:00:00Z",
        "completed_utc": "2027-01-01T01:01:00Z",
        "windows_boot_utc": None,
        "restarted_windows_boot_utc": None,
        "riverswarm_sha256": CLI,
        "qemu_sha256": QEMU,
        "installer": dict(IsoSha256=evidence.ISO, LoaderSha256=evidence.LOADER,
                          KernelSha256=evidence.KERNEL, InstallerSha256="5" * 64),
        "boots": [record(i) for i in range(3)],
    }


def restart_pair():
    before = receipt()
    before.update(status="passed-kept", deleted=False, windows_boot_utc="2027-01-01T00:05:00Z")
    after = deepcopy(before)
    after.update(status="passed", deleted=True, started_utc="2027-01-01T01:08:00Z",
                 restarted_windows_boot_utc="2027-01-01T01:06:00Z",
                 completed_utc="2027-01-01T01:08:12Z")
    after["boots"].append(record(3))
    return before, after


@unittest.skipUnless(os.name == "nt", "Windows guest receipts")
class EvidenceTests(unittest.TestCase):
    def test_three_boot_proof_does_not_claim_a_host_restart(self):
        result = evidence.verify(receipt(), "software", CLI, QEMU)
        self.assertEqual(result, dict(boots=3, persistent_files=2, accelerator="tcg",
                                      windows_restarted=False, controls_checked=False))

    def test_fourth_boot_requires_original_record_and_intervening_reboot(self):
        before, after = restart_pair()
        self.assertTrue(evidence.verify(after, "software", CLI, QEMU, before)["windows_restarted"])
        with self.assertRaises(ValueError):
            evidence.verify(after, "software", CLI, QEMU)
        with self.assertRaises(ValueError):
            evidence.verify(before, "software", CLI, QEMU)
        for reboot in ("2027-01-01T00:05:00Z", "2027-01-01T01:00:30Z", "2027-01-01T01:08:01Z"):
            with self.subTest(reboot=reboot), self.assertRaises(ValueError):
                evidence.verify(dict(after, restarted_windows_boot_utc=reboot), "software", CLI, QEMU, before)

    def test_rejects_unrelated_host_history_even_if_hashes_match(self):
        before, after = restart_pair()
        for field, replacement in (("id", "3" * 32), ("name", "rsboot-444444444444"),
                                   ("qemu_sha256", "4" * 64), ("riverswarm_sha256", "8" * 64),
                                   ("installer", dict(before["installer"], InstallerSha256="6" * 64))):
            with self.subTest(field=field), self.assertRaises(ValueError):
                evidence.verify(after, "software", CLI, QEMU, dict(before, **{field: replacement}))
        before["boots"][1]["boot_id"] = "22223333-aaaa-4123-8abc-444444444444"
        with self.assertRaises(ValueError):
            evidence.verify(after, "software", CLI, QEMU, before)

    def test_rejects_false_positive_guest_runs(self):
        for field, value in (("shutdown", "guest-reset"), ("disk_only", False),
                             ("accelerator", "whpx"), ("phase", "mutate"),
                             ("boot_id", record(0)["boot_id"]), ("first_sha256", "0" * 64),
                             ("second_sha256", "-"), ("second_sha256", "1" * 64),
                             ("second_sha256", "3" * 64), ("cli_pid", 0), ("elapsed_ms", False)):
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                final = receipt()
                final["boots"][-1][field] = value
                evidence.verify(final, "software", CLI, QEMU)

    def test_incomplete_cleanup_wrong_binary_and_ambiguous_json_fail(self):
        for field, value in (("deleted", False), ("stage", "delete"), ("status", "failed"),
                             ("accel", "native"), ("riverswarm_sha256", QEMU),
                             ("installer", dict(receipt()["installer"], IsoSha256="7" * 64))):
            with self.subTest(field=field), self.assertRaises(ValueError):
                evidence.verify(dict(receipt(), **{field: value}), "software", CLI, QEMU)
        with self.assertRaises(ValueError):
            evidence.unique([("deleted", False), ("deleted", True)])

    def test_control_proof_needs_a_distinct_disk_and_both_process_exits(self):
        control = dict(manager_pid=77, engine_pid=111, manager_interrupted=False, engine_exited=True)
        other = dict(control, manager_pid=88, engine_pid=222, manager_interrupted=True)
        controls = dict(receipt(), id="f" * 32, control=control, crash=other)
        self.assertTrue(evidence.verify(receipt(), "software", CLI, QEMU,
                                        controls=controls)["controls_checked"])
        for changes in (dict(id="e" * 32), dict(crash=control), dict(deleted=False),
                        dict(control=dict(control, engine_exited=False))):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                evidence.verify(receipt(), "software", CLI, QEMU, controls=dict(controls, **changes))
