"""The noninteractive observer still has to detect every hidden application window."""

import os
import unittest
from unittest.mock import patch

import vm_desktop as vm


@unittest.skipUnless(os.name == "nt", "Windows-only desktop states")
class WindowVisibility(unittest.TestCase):
    def setUp(self):
        self.styles = {1: 0x10000000, 2: 0x50000000, 3: 0x50000000}
        self.enterContext(patch.object(vm, "window_long", lambda hwnd, _: self.styles[hwnd]))
        self.enterContext(patch.object(vm, "parent", lambda hwnd: hwnd - 1))
        self.enterContext(patch.object(vm, "is_visible", return_value=False))

    def test_interactive_session_requires_native_visibility(self):
        with patch.object(vm, "interactive_station", return_value=True):
            self.assertFalse(vm.visible(3))

    def test_service_observer_checks_the_whole_application_hierarchy(self):
        with patch.object(vm, "interactive_station", return_value=False):
            self.assertTrue(vm.visible(3))
            for hidden in self.styles:
                with self.subTest(hidden=hidden):
                    self.styles[hidden] ^= 0x10000000
                    self.assertFalse(vm.visible(3))
                    self.styles[hidden] ^= 0x10000000

    def test_disconnected_child_is_never_accepted(self):
        with patch.object(vm, "interactive_station", return_value=False):
            self.styles[1] |= 0x40000000
            self.assertFalse(vm.visible(3))
            self.assertFalse(vm.visible(0))
