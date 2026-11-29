"""Security boundary for the source bundle's pinned vendor exception."""
import importlib.util
from pathlib import Path
import unittest

SCRIPT = Path(__file__).resolve().parents[2] / 'Deploy/pharos-server/package_source.py'
spec = importlib.util.spec_from_file_location('package_source', SCRIPT)
package_source = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package_source)


class SourceBundleNames(unittest.TestCase):
    def test_provider_license_exception_is_exact(self):
        self.assertTrue(package_source.reviewed_web_resource(Path('apps/web/public/provider-icons/LICENSE')))
        self.assertFalse(package_source.reviewed_web_resource(Path('apps/web/public/other/LICENSE')))
        self.assertFalse(package_source.reviewed_web_resource(Path('apps/web/public/provider-icons/UNKNOWN')))
        self.assertTrue(package_source.reviewed_web_resource(Path('apps/web/public/provider-icons/codex-color.svg')))

    def test_only_reviewed_upstream_plugin_name_is_exempt(self):
        self.assertFalse(package_source.forbidden(Path('apps/web/vendor/dsh/plugins/dsh-client-ui-secret-mask/client.js')))
        self.assertFalse(package_source.forbidden(Path('apps/web/vendor/dsh/LICENSES/dsh-client-ui-secret-mask/LICENSE')))
        self.assertTrue(package_source.forbidden(Path('apps/web/vendor/dsh/plugins/dsh-client-ui-secret-mask/credentials.json')))
        self.assertTrue(package_source.forbidden(Path('apps/web/vendor/dsh/plugins/dsh-client-ui-secret-mask/private.key')))
        self.assertTrue(package_source.forbidden(Path('apps/web/vendor/dsh/plugins/another-secret/client.js')))
        self.assertTrue(package_source.forbidden(Path('apps/web/public/dsh-client-ui-secret-mask/client.js')))

if __name__ == '__main__':
    unittest.main()
