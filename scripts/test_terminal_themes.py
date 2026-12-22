"""Tests for scripts/terminal-themes.py."""

import importlib.util
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("terminal_themes", Path(__file__).with_name("terminal-themes.py"))
themes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(themes)

PALETTE = "\n".join(f"palette = {i}=#0000{i:02x}" for i in range(16))


class TerminalThemes(unittest.TestCase):
    def test_reads_a_theme(self):
        theme = themes.parse("Some Light", f"# note\n{PALETTE}\nbackground = ffffff\nforeground = #102030\nbold-color = ffffff\n")
        self.assertEqual((theme["id"], theme["light"], theme["background"]), ("some-light", True, 0xFFFFFF))
        self.assertEqual((theme["cursor"], theme["cursorText"], theme["selection"]), (0x102030, 0xFFFFFF, None))
        self.assertEqual(theme["palette"][15], 15)

    def test_refuses_what_it_cannot_draw(self):
        with self.assertRaisesRegex(ValueError, "missing foreground"):
            themes.parse("Half", f"{PALETTE}\nbackground = #000000")
        with self.assertRaisesRegex(ValueError, "not a color"):
            themes.parse("Bad", "background = red")
        with self.assertRaisesRegex(ValueError, "plain theme name"):
            themes.parse('a"b', "")

    def test_the_bundled_themes_load_with_the_default_first(self):
        found = themes.load()
        self.assertEqual(found[0]["id"], "sheprd-dark")
        self.assertEqual(len(found), len(list(themes.THEMES.iterdir())) + 1)

    def test_the_generated_files_are_current(self):
        self.assertEqual(themes.main(["--check"]), 0)


if __name__ == "__main__":
    unittest.main()
