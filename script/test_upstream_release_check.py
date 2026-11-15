import importlib.machinery
import importlib.util
import unittest
from pathlib import Path

path = str(Path(__file__).parent / "upstream-release-check")
spec = importlib.util.spec_from_loader(
    "upstream_release_check", importlib.machinery.SourceFileLoader("upstream_release_check", path)
)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)


class LatestStableTag(unittest.TestCase):
    def test_compares_numbers_not_strings(self):
        self.assertEqual(check.latest_stable_tag(["v1.9.0", "v1.28.0"]), "v1.28.0")

    def test_ignores_pre_tags(self):
        tags = ["v1.28.1", "v1.29.0-pre", "v1.30.0-pre", "v1.28.0"]
        self.assertEqual(check.latest_stable_tag(tags), "v1.28.1")

    def test_only_pre_tags_gives_none(self):
        self.assertIsNone(check.latest_stable_tag(["v1.29.0-pre"]))


class IsNewer(unittest.TestCase):
    def test_newer_tag(self):
        self.assertTrue(check.is_newer("v1.29.0", "1.28.1"))

    def test_same_version(self):
        self.assertFalse(check.is_newer("v1.28.1", "1.28.1"))

    def test_older_tag(self):
        self.assertFalse(check.is_newer("v1.9.0", "1.28.1"))

    def test_compares_numbers_not_strings(self):
        self.assertTrue(check.is_newer("v1.28.0", "1.9.0"))


class TicketText(unittest.TestCase):
    def test_summary(self):
        self.assertEqual(check.summary("v1.29.0"), "Merge upstream Zed v1.29.0 into develop")

    def test_body_has_tag_version_and_release_link(self):
        body = check.ticket_body("v1.29.0", "1.28.1")
        self.assertIn("v1.29.0", body)
        self.assertIn("1.28.1", body)
        self.assertIn("https://github.com/zed-industries/zed/releases/tag/v1.29.0", body)
        self.assertIn("script/bundle-mac", body)


if __name__ == "__main__":
    unittest.main()
