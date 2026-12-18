import unittest
from unittest.mock import patch
from urllib.error import HTTPError

from release_version import published, select_tag


class ReleaseVersionTests(unittest.TestCase):
    def test_first_release_and_minor_bump(self):
        self.assertEqual(select_tag("0.1.0", [], []), "v0.1.0")
        self.assertEqual(select_tag("0.2.0", ["v0.1.9"], []), "v0.2.0")

    def test_pushes_increment_the_highest_stable_patch_numerically(self):
        tags = ["v0.1.10", "v0.1.9", "v1.0.0-rc.1", "backup"]
        for expected in ["v0.1.11", "v0.1.12", "v0.1.13"]:
            tag = select_tag("0.1.0", tags, [])
            self.assertEqual(tag, expected)
            tags.append(tag)

    def test_retry_reuses_tag_even_after_later_release(self):
        tags = ["v0.1.1", "v0.1.2"]
        self.assertEqual(select_tag("0.1.0", tags, ["v0.1.1"]), "v0.1.1")

    def test_manual_tag_must_be_stable_and_point_at_head(self):
        self.assertEqual(select_tag("0.1.0", ["v1.0.0"], ["v1.0.0"], "v1.0.0"), "v1.0.0")
        for tag in ["v2.0.0", "v1.0", "v01.0.0"]:
            with self.assertRaises(ValueError):
                select_tag("0.1.0", ["v1.0.0"], ["v1.0.0"], tag)

    @patch.dict("os.environ", GITHUB_API_URL="https://example.com", GITHUB_REPOSITORY="owner/gcm", GH_TOKEN="test")
    @patch("release_version.urlopen")
    def test_only_missing_release_allows_republishing_a_tag(self, request):
        self.assertTrue(published("v0.1.0"))
        request.side_effect = HTTPError("url", 404, "missing", {}, None)
        self.assertFalse(published("v0.1.0"))
        request.side_effect = HTTPError("url", 403, "denied", {}, None)
        with self.assertRaises(HTTPError):
            published("v0.1.0")
